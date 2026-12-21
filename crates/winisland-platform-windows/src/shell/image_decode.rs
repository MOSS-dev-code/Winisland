// Modified by MOSS-dev-code, 2026-12;
use std::path::Path;

use image::codecs::jpeg::JpegEncoder;
use windows::Win32::Foundation::GENERIC_READ;
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICBitmapFrameDecode,
    IWICBitmapSource, IWICImagingFactory, IWICPalette, WICBitmapDitherTypeNone,
    WICBitmapInterpolationModeFant, WICBitmapPaletteTypeCustom, WICDecodeMetadataCacheOnLoad,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::core::{HSTRING, Interface};
use winisland_platform::PlatformError;

use crate::com::ComGuard;

const JPEG_QUALITY: u8 = 88;
/// Input bounds applied before WIC materializes the first frame, so an
/// untrusted attachment cannot force a huge decode or scale allocation.
const MAX_EDGE: u32 = 8192;
const MAX_PIXELS: u64 = 64 * 1024 * 1024;

/// Decodes the first frame of an image through Windows Imaging Component
/// (HEIC/HEIF, JPEG XR, and the other formats Windows ships codecs for), scales
/// its longest side to at most `max_side` with high-quality resampling,
/// composites transparency onto white, and returns JPEG bytes.
///
/// Blocking; call off the UI thread.
pub(super) fn decode_jpeg(path: &Path, max_side: u32) -> Result<Vec<u8>, PlatformError> {
    if max_side == 0 {
        return Err(PlatformError::backend(
            "The maximum image side must be greater than zero",
        ));
    }
    if path.as_os_str().is_empty() {
        return Err(PlatformError::backend("The image path is empty"));
    }
    let _com = ComGuard::mta()?;
    let filename = HSTRING::from(path.as_os_str());
    // SAFETY: `_com` initialized COM on this thread; the factory is created
    // process-wide from a fixed CLSID and owned by the returned interface.
    let factory: IWICImagingFactory =
        unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }
            .map_err(|error| failed("start the Windows imaging component", error))?;
    // SAFETY: `filename` is a live NUL-terminated wide string and WIC owns the
    // decoder it creates, reading the file under the requested access mode.
    let decoder = unsafe {
        factory.CreateDecoderFromFilename(
            &filename,
            None,
            GENERIC_READ,
            WICDecodeMetadataCacheOnLoad,
        )
    }
    .map_err(|error| {
        failed(
            "decode the image (its format may be unsupported by Windows or the file may be damaged)",
            error,
        )
    })?;
    // SAFETY: The decoder is live and index 0 is its first frame.
    let frame = unsafe { decoder.GetFrame(0) }
        .map_err(|error| failed("read the first image frame", error))?;
    let (width, height) = frame_size(&frame)?;
    // `frame` is live and implements IWICBitmapSource; the cast is a safe query.
    let mut source: IWICBitmapSource = frame
        .cast()
        .map_err(|error| failed("read the image pixels", error))?;
    let (target_width, target_height) = scaled_size(width, height, max_side);
    if target_width != width || target_height != height {
        // SAFETY: The factory, source, and scaler are live; both target
        // dimensions were derived from the validated source size and are at
        // least 1, so the scaler only shrinks the frame.
        let scaler = unsafe { factory.CreateBitmapScaler() }
            .map_err(|error| failed("prepare the image scaler", error))?;
        // SAFETY: `source` is live and the target size is the validated one.
        unsafe {
            scaler.Initialize(
                &source,
                target_width,
                target_height,
                WICBitmapInterpolationModeFant,
            )
        }
        .map_err(|error| failed("scale the image", error))?;
        // `scaler` is live and implements IWICBitmapSource; the cast is a safe query.
        source = scaler
            .cast()
            .map_err(|error| failed("read the scaled image pixels", error))?;
    }
    // SAFETY: The format converter is created by the live factory for this source.
    let converter = unsafe { factory.CreateFormatConverter() }
        .map_err(|error| failed("prepare the image pixel conversion", error))?;
    // SAFETY: `source` and `converter` are live; the destination is a fixed
    // WIC pixel format and the palette is unused for a non-indexed target.
    unsafe {
        converter.Initialize(
            &source,
            &GUID_WICPixelFormat32bppPBGRA,
            WICBitmapDitherTypeNone,
            None::<&IWICPalette>,
            0.0,
            WICBitmapPaletteTypeCustom,
        )
    }
    .map_err(|error| failed("convert the image pixels", error))?;
    // `converter` is live and implements IWICBitmapSource; the cast is a safe query.
    let pixels: IWICBitmapSource = converter
        .cast()
        .map_err(|error| failed("read the converted image pixels", error))?;
    let (output_width, output_height) = source_size(&pixels)?;
    let row = output_width as usize * 4;
    let stride = u32::try_from(row)
        .map_err(|_| PlatformError::backend("The image row size is too large"))?;
    let length = row
        .checked_mul(output_height as usize)
        .ok_or_else(|| PlatformError::backend("The image pixel buffer is too large"))?;
    let mut buffer = vec![0_u8; length];
    // SAFETY: `pixels` is live; a null rectangle asks for the whole bitmap,
    // `stride` is its BGRA row size, and `buffer` holds exactly
    // stride * height bytes for the size just read from the same source.
    unsafe { pixels.CopyPixels(std::ptr::null(), stride, &mut buffer) }
        .map_err(|error| failed("copy the image pixels", error))?;
    let rgb = composite_on_white(&buffer);
    let image = image::RgbImage::from_raw(output_width, output_height, rgb)
        .ok_or_else(|| PlatformError::backend("The image pixel buffer is inconsistent"))?;
    let mut jpeg = Vec::new();
    JpegEncoder::new_with_quality(&mut jpeg, JPEG_QUALITY)
        .encode_image(&image)
        .map_err(|error| {
            PlatformError::backend(format!("Cannot encode the image as JPEG: {error}"))
        })?;
    Ok(jpeg)
}

fn failed(action: impl std::fmt::Display, error: windows::core::Error) -> PlatformError {
    PlatformError::backend(format!("Cannot {action}: {error}"))
}

fn frame_size(frame: &IWICBitmapFrameDecode) -> Result<(u32, u32), PlatformError> {
    let mut width = 0;
    let mut height = 0;
    // SAFETY: The frame is live and both out pointers reference live locals.
    unsafe { frame.GetSize(&mut width, &mut height) }
        .map_err(|error| failed("read the image size", error))?;
    validate_size(width, height)
}

fn source_size(source: &IWICBitmapSource) -> Result<(u32, u32), PlatformError> {
    let mut width = 0;
    let mut height = 0;
    // SAFETY: The source is live and both out pointers reference live locals.
    unsafe { source.GetSize(&mut width, &mut height) }
        .map_err(|error| failed("read the image size", error))?;
    validate_size(width, height)
}

fn validate_size(width: u32, height: u32) -> Result<(u32, u32), PlatformError> {
    if width == 0 || height == 0 {
        return Err(PlatformError::backend("The image has no pixels"));
    }
    if width > MAX_EDGE || height > MAX_EDGE {
        return Err(PlatformError::backend(format!(
            "The image size {width}x{height} exceeds the {MAX_EDGE}-pixel limit per side"
        )));
    }
    let pixels = u64::from(width) * u64::from(height);
    if pixels > MAX_PIXELS {
        return Err(PlatformError::backend(format!(
            "The image size {width}x{height} exceeds the {MAX_PIXELS}-pixel limit"
        )));
    }
    Ok((width, height))
}

/// Keeps the aspect ratio while fitting the longest side within `max_side`.
fn scaled_size(width: u32, height: u32, max_side: u32) -> (u32, u32) {
    let longest = width.max(height);
    if longest <= max_side {
        return (width, height);
    }
    let scale = u64::from(max_side);
    let longest = u64::from(longest);
    let target_width = (u64::from(width) * scale / longest).max(1) as u32;
    let target_height = (u64::from(height) * scale / longest).max(1) as u32;
    (target_width.min(max_side), target_height.min(max_side))
}

/// Composites premultiplied BGRA pixels over opaque white and packs them as
/// tightly stored RGB for the JPEG encoder.
fn composite_on_white(pixels: &[u8]) -> Vec<u8> {
    let mut rgb = Vec::with_capacity(pixels.len() / 4 * 3);
    for pixel in pixels.as_chunks::<4>().0 {
        let under = 255 - pixel[3];
        rgb.push(pixel[2].saturating_add(under));
        rgb.push(pixel[1].saturating_add(under));
        rgb.push(pixel[0].saturating_add(under));
    }
    rgb
}

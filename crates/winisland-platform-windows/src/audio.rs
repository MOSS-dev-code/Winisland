// Modified by MOSS-dev-code, 2026-12;
mod capture;
mod outputs;
mod volume;

use winisland_platform::{
    AudioMeter, AudioOutputDevice, AudioProvider, PlatformError, ProcessCapture, VolumeEndpoint,
    VolumeState,
};

pub struct WindowsAudio;

pub(crate) fn process_loopback_available() -> bool {
    capture::process_loopback_available()
}

impl AudioProvider for WindowsAudio {
    fn open_volume_endpoint(&self) -> Result<Box<dyn VolumeEndpoint>, PlatformError> {
        Ok(Box::new(volume::WindowsVolumeEndpoint::new()?))
    }

    fn open_meter(&self) -> Result<Box<dyn AudioMeter>, PlatformError> {
        Ok(Box::new(capture::WindowsAudioMeter::new()?))
    }

    fn open_process_capture(
        &self,
        process_id: u32,
    ) -> Result<Box<dyn ProcessCapture>, PlatformError> {
        Ok(Box::new(capture::WindowsProcessCapture::new(process_id)?))
    }

    fn volume(&self) -> Result<VolumeState, PlatformError> {
        let mut endpoint = volume::WindowsVolumeEndpoint::new()?;
        if !endpoint.ensure_endpoint() {
            return Err(PlatformError::Unavailable("volume control"));
        }
        endpoint
            .read()
            .ok_or(PlatformError::Unavailable("volume control"))
    }

    fn set_volume(&self, level: f32) -> Result<(), PlatformError> {
        let mut endpoint = volume::WindowsVolumeEndpoint::new()?;
        if endpoint.ensure_endpoint()
            && endpoint.apply(winisland_platform::VolumeCommand::SetLevel(level))
        {
            Ok(())
        } else {
            Err(PlatformError::Unavailable("volume control"))
        }
    }

    fn toggle_mute(&self) -> Result<(), PlatformError> {
        let mut endpoint = volume::WindowsVolumeEndpoint::new()?;
        if endpoint.ensure_endpoint()
            && endpoint.apply(winisland_platform::VolumeCommand::ToggleMute)
        {
            Ok(())
        } else {
            Err(PlatformError::Unavailable("volume control"))
        }
    }

    fn output_devices(&self) -> Result<Vec<AudioOutputDevice>, PlatformError> {
        outputs::output_devices()
    }

    fn set_default_output(&self, id: &str) -> Result<(), PlatformError> {
        outputs::set_default_output(id)
    }
}

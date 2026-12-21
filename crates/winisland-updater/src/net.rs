// Modified by MOSS-dev-code, 2026-12;
use std::io::Read;
use std::net::{Ipv4Addr, Ipv6Addr};
use std::sync::Arc;
use std::time::Duration;

use url::{Host, Url};

use crate::failure::Failure;

pub const MAX_REDIRECTS: usize = 10;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const META_TIMEOUT: Duration = Duration::from_secs(30);
const READ_TIMEOUT: Duration = Duration::from_secs(30);
const WRITE_TIMEOUT: Duration = Duration::from_secs(30);
const USER_AGENT: &str = concat!("WinIslandUpdater/", env!("CARGO_PKG_VERSION"));

fn is_loopback_host(host: &Host<&str>) -> bool {
    match host {
        Host::Domain(domain) => domain.eq_ignore_ascii_case("localhost"),
        Host::Ipv4(address) => *address == Ipv4Addr::LOCALHOST,
        Host::Ipv6(address) => *address == Ipv6Addr::LOCALHOST,
    }
}

pub fn is_loopback_url(url: &Url) -> bool {
    url.host().is_some_and(|host| is_loopback_host(&host))
}

/// HTTPS is required everywhere except loopback HTTP, which exists only so the
/// updater can be exercised against a local server. Userinfo is always rejected.
pub fn validate_fetch_url(url: &Url, require_loopback: bool) -> Result<(), Failure> {
    if !url.username().is_empty() || url.password().is_some() {
        return Err(Failure::new("url_userinfo", "更新地址无效"));
    }
    let Some(host) = url.host() else {
        return Err(Failure::new("url_host_missing", "更新地址无效"));
    };
    let loopback = is_loopback_host(&host);
    match url.scheme() {
        "https" => {
            if require_loopback && !loopback {
                return Err(Failure::new(
                    "loopback_required",
                    "更新地址必须为本机 loopback 地址",
                ));
            }
            Ok(())
        }
        "http" => {
            if loopback {
                Ok(())
            } else {
                Err(Failure::new("insecure_url", "更新地址必须使用 HTTPS"))
            }
        }
        _ => Err(Failure::new("unsupported_scheme", "更新地址无效")),
    }
}

pub fn validate_manifest_endpoint(url: &Url, require_loopback: bool) -> Result<(), Failure> {
    validate_fetch_url(url, require_loopback)?;
    if url.fragment().is_some() {
        return Err(Failure::new("manifest_url_invalid", "更新地址无效"));
    }
    Ok(())
}

fn is_redirect(status: u16) -> bool {
    matches!(status, 301 | 302 | 303 | 307 | 308)
}

pub struct Net {
    metadata: ureq::Agent,
    data: ureq::Agent,
    require_loopback: bool,
}

impl Net {
    pub fn new(require_loopback: bool) -> Result<Self, Failure> {
        let tls = Arc::new(
            ureq::native_tls::TlsConnector::new()
                .map_err(|_| Failure::new("network_unreachable", "无法连接更新服务器"))?,
        );
        let metadata = ureq::AgentBuilder::new()
            .redirects(0)
            .timeout_connect(CONNECT_TIMEOUT)
            .timeout(META_TIMEOUT)
            .user_agent(USER_AGENT)
            .try_proxy_from_env(false)
            .tls_connector(Arc::clone(&tls))
            .build();
        let data = ureq::AgentBuilder::new()
            .redirects(0)
            .timeout_connect(CONNECT_TIMEOUT)
            .timeout_read(READ_TIMEOUT)
            .timeout_write(WRITE_TIMEOUT)
            .user_agent(USER_AGENT)
            .try_proxy_from_env(false)
            .tls_connector(tls)
            .build();
        Ok(Self {
            metadata,
            data,
            require_loopback,
        })
    }

    pub fn validate(&self, url: &Url) -> Result<(), Failure> {
        validate_fetch_url(url, self.require_loopback)
    }

    /// Performs a GET and follows redirects manually so every hop can be checked
    /// against the same scheme/host policy. No cookies or credentials are sent.
    pub fn get(
        &self,
        data: bool,
        url: &Url,
        headers: &[(&str, &str)],
    ) -> Result<ureq::Response, Failure> {
        let agent = if data { &self.data } else { &self.metadata };
        let mut current = url.clone();
        for hop in 0..=MAX_REDIRECTS {
            self.validate(&current)?;
            let mut request = agent
                .get(current.as_str())
                .set("Accept-Encoding", "identity")
                .set("Accept", "*/*");
            for (name, value) in headers {
                request = request.set(name, value);
            }
            let response = match request.call() {
                Ok(response) => response,
                Err(ureq::Error::Status(_, _)) => {
                    return Err(Failure::new("http_status", "更新服务器返回异常响应"));
                }
                Err(ureq::Error::Transport(_)) => {
                    return Err(Failure::new("network_unreachable", "无法连接更新服务器"));
                }
            };
            let status = response.status();
            if is_redirect(status) {
                if hop == MAX_REDIRECTS {
                    return Err(Failure::new(
                        "too_many_redirects",
                        "更新服务器重定向次数过多",
                    ));
                }
                let location = response.header("Location").map(str::to_owned);
                drop(response);
                let Some(location) = location else {
                    return Err(Failure::new("bad_redirect", "更新服务器重定向无效"));
                };
                let next = current
                    .join(&location)
                    .map_err(|_| Failure::new("bad_redirect", "更新服务器重定向无效"))?;
                self.validate(&next)?;
                current = next;
                continue;
            }
            return Ok(response);
        }
        Err(Failure::new(
            "too_many_redirects",
            "更新服务器重定向次数过多",
        ))
    }

    pub fn get_bytes(&self, url: &Url, max_bytes: u64) -> Result<Vec<u8>, Failure> {
        let response = self.get(false, url, &[])?;
        if response.status() != 200 {
            return Err(Failure::new("http_status", "更新服务器返回异常响应"));
        }
        let mut bytes = Vec::new();
        let mut reader = response.into_reader().take(max_bytes.saturating_add(1));
        reader
            .read_to_end(&mut bytes)
            .map_err(|_| Failure::new("network_read_failed", "读取更新服务器数据失败"))?;
        if bytes.len() as u64 > max_bytes {
            return Err(Failure::new(
                "response_too_large",
                "更新服务器返回的数据过大",
            ));
        }
        Ok(bytes)
    }
}

//! Configuración leída de una vez al arrancar: cero lecturas de entorno fuera de acá.

/// Caché máxima permitida: 7 días.
pub const CACHE_MAX: u64 = 7 * 24 * 3600;

#[derive(Debug, Clone)]
pub struct Config {
    /// TTL de los archivos subidos, en segundos (TTL_DAYS, por defecto 7 días).
    pub ttl_secs: u64,
    /// Cada cuánto corre el janitor (JANITOR_SECS, por defecto 1800).
    pub janitor_secs: u64,
    pub port: u16,
    /// Segundos de Cache-Control (CACHE_SECONDS, por defecto 600, tope 7 días).
    pub cache_secs: u64,
    /// Base https del túnel (PUBLIC_URL), si hay túnel público delante.
    pub public_url: Option<String>,
    /// IP a mostrar en el QR: env IP o la de la LAN detectada.
    pub lan_ip: String,
    /// NO_OPEN presente: no abrir el navegador solo.
    pub no_open: bool,
}

impl Config {
    pub fn from_env() -> Self {
        Self::parse(|k| std::env::var(k).ok())
    }

    /// Parsea desde un getter (tests sin tocar el entorno real).
    pub fn parse<F: Fn(&str) -> Option<String>>(get: F) -> Self {
        let ttl_secs = get("TTL_DAYS")
            .and_then(|v| v.trim().parse::<f64>().ok())
            .filter(|d| d.is_finite() && *d > 0.0)
            .map_or(7 * 86_400, |d| (d * 86_400.0) as u64);
        let janitor_secs = get("JANITOR_SECS")
            .and_then(|v| v.parse::<u64>().ok())
            .filter(|s| *s > 0)
            .unwrap_or(1800);
        let port: u16 = get("PORT").and_then(|p| p.parse().ok()).unwrap_or(8080);
        let cache_secs = get("CACHE_SECONDS")
            .and_then(|v| v.trim().parse::<u64>().ok())
            .unwrap_or(600)
            .min(CACHE_MAX);
        // PUBLIC_URL: base https del túnel (https://cueva.tunombre.ts.net), para QR y /url
        let public_url = get("PUBLIC_URL")
            .map(|u| u.trim().trim_end_matches('/').to_string())
            .filter(|u| !u.is_empty());
        let lan_ip = get("IP").unwrap_or_else(detect_lan_ip);
        Self { ttl_secs, janitor_secs, port, cache_secs, public_url, lan_ip, no_open: get("NO_OPEN").is_some() }
    }

    pub fn is_public(&self) -> bool {
        self.public_url.is_some()
    }

    /// Cache-Control para archivos: `public` solo si hay HTTPS público delante.
    pub fn cache_header(&self) -> axum::http::HeaderValue {
        let scope = if self.is_public() { "public" } else { "private" };
        axum::http::HeaderValue::from_str(&format!("{scope}, max-age={}", self.cache_secs))
            .unwrap_or_else(|_| axum::http::HeaderValue::from_static("private, max-age=600"))
    }
}

/// IP de la LAN (UDP connect no manda paquetes)
fn detect_lan_ip() -> String {
    std::net::UdpSocket::bind("0.0.0.0:0")
        .and_then(|s| s.connect("10.255.255.255:1").or_else(|_| s.connect("8.8.8.8:80")).and_then(|_| s.local_addr()))
        .map_or("127.0.0.1".into(), |a| a.ip().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn cfg(vars: &[(&str, &str)]) -> Config {
        let m: HashMap<String, String> = vars.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        Config::parse(|k| m.get(k).cloned())
    }

    #[test]
    fn defaults() {
        // IP fija: sin red en el test
        let c = cfg(&[("IP", "192.168.1.5")]);
        assert_eq!(c.ttl_secs, 7 * 86_400);
        assert_eq!(c.janitor_secs, 1800);
        assert_eq!(c.port, 8080);
        assert_eq!(c.cache_secs, 600);
        assert_eq!(c.public_url, None);
        assert!(!c.is_public());
        assert_eq!(c.lan_ip, "192.168.1.5");
        assert!(!c.no_open);
        assert_eq!(c.cache_header(), "private, max-age=600");
    }

    #[test]
    fn overrides() {
        let c = cfg(&[
            ("TTL_DAYS", "0.5"),
            ("JANITOR_SECS", "60"),
            ("PORT", "9090"),
            ("CACHE_SECONDS", "120"),
            ("PUBLIC_URL", "https://cueva.example.ts.net///"),
            ("IP", "10.0.0.2"),
            ("NO_OPEN", "1"),
        ]);
        assert_eq!(c.ttl_secs, (0.5 * 86_400.0) as u64);
        assert_eq!(c.janitor_secs, 60);
        assert_eq!(c.port, 9090);
        assert_eq!(c.cache_secs, 120);
        assert_eq!(c.public_url.as_deref(), Some("https://cueva.example.ts.net"));
        assert!(c.is_public());
        assert!(c.no_open);
        assert_eq!(c.cache_header(), "public, max-age=120");
    }

    #[test]
    fn invalid_values_fall_back_and_cache_is_capped() {
        let c = cfg(&[("TTL_DAYS", "-3"), ("JANITOR_SECS", "0"), ("PORT", "xyz"), ("CACHE_SECONDS", "999999999"), ("IP", "1.2.3.4")]);
        assert_eq!(c.ttl_secs, 7 * 86_400);
        assert_eq!(c.janitor_secs, 1800);
        assert_eq!(c.port, 8080);
        assert_eq!(c.cache_secs, CACHE_MAX);
        let c = cfg(&[("TTL_DAYS", "abc"), ("PUBLIC_URL", "  "), ("IP", "1.2.3.4")]);
        assert_eq!(c.ttl_secs, 7 * 86_400);
        assert_eq!(c.public_url, None);
    }
}

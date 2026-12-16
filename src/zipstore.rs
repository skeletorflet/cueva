//! ZIP mínimo sin dependencias externas.
//!
//! Método "store" (sin comprimir: las fotos ya vienen comprimidas) con data
//! descriptors para poder streamear sin leer dos veces ni cargar en RAM.

use std::{
    io::{self, Read, Write},
    time::{SystemTime, UNIX_EPOCH},
};

const LOCAL: u32 = 0x0403_4b50;
const CENTRAL: u32 = 0x0201_4b50;
const DESC: u32 = 0x0807_4b50;
const EOCD: u32 = 0x0605_4b50;
const FLAG_UTF8: u16 = 0x0800;
const FLAG_DESC: u16 = 0x0008;

const fn crc_table() -> [u32; 256] {
    let mut t = [0u32; 256];
    let mut i = 0;
    while i < 256 {
        let mut c = i as u32;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
            k += 1;
        }
        t[i] = c;
        i += 1;
    }
    t
}
static TABLE: [u32; 256] = crc_table();

fn crc32(mut crc: u32, buf: &[u8]) -> u32 {
    crc = !crc;
    for &b in buf {
        crc = TABLE[((crc ^ b as u32) & 0xff) as usize] ^ (crc >> 8);
    }
    !crc
}

/// días desde 1970 -> (año, mes, día) en UTC
fn civil(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as i64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// epoch (segundos) -> (hora, fecha) formato MS-DOS
fn dos_time(secs: u64) -> (u16, u16) {
    let (y, mo, d) = civil((secs / 86_400) as i64);
    let rem = secs % 86_400;
    let (h, mi, s) = (rem / 3600, (rem % 3600) / 60, rem % 60);
    let date = (((y.clamp(1980, 2107) - 1980) as u16) << 9) | ((mo as u16) << 5) | d as u16;
    let time = ((h as u16) << 11) | ((mi as u16) << 5) | (s as u16 / 2);
    (time, date)
}

struct Entry {
    name: String,
    crc: u32,
    size: u32,
    offset: u64,
    time: u16,
    date: u16,
}

pub struct Writer<W: Write> {
    out: W,
    offset: u64,
    entries: Vec<Entry>,
}

fn zip_err(msg: impl Into<String>) -> io::Error {
    io::Error::other(msg.into())
}

impl<W: Write> Writer<W> {
    pub fn new(out: W) -> Self {
        Self { out, offset: 0, entries: Vec::new() }
    }

    fn put(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.out.write_all(bytes)?;
        self.offset += bytes.len() as u64;
        Ok(())
    }

    /// Agrega un archivo. `size` es el tamaño declarado: se usa para rechazar
    /// entradas que no entran en un ZIP clásico (4 GiB).
    pub fn add(&mut self, name: &str, reader: &mut impl Read, size: u64, mtime: Option<SystemTime>) -> io::Result<()> {
        if size > u32::MAX as u64 {
            return Err(zip_err("archivo de más de 4 GB, descargalo por separado"));
        }
        if self.offset > u32::MAX as u64 {
            return Err(zip_err("el lote supera 4 GB, elegí menos archivos"));
        }
        let secs = mtime
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_secs());
        let (time, date) = dos_time(secs);

        // nombre único dentro del zip
        let mut name = name.replace(['\\', '/'], "_");
        let mut n = 1;
        while self.entries.iter().any(|e| e.name == name) {
            n += 1;
            name = match name.rsplit_once(" (") {
                Some((stem, tail)) if tail.ends_with(')') && tail[..tail.len() - 1].parse::<u32>().is_ok() => {
                    format!("{stem} ({n})")
                }
                _ => {
                    let (stem, ext) = match name.rsplit_once('.') {
                        Some((s, e)) => (s.to_string(), format!(".{e}")),
                        None => (name.clone(), String::new()),
                    };
                    format!("{stem} ({n}){ext}")
                }
            };
        }
        let raw = name.as_bytes();
        let flags = FLAG_UTF8 | FLAG_DESC;
        let offset = self.offset;

        let mut h = Vec::with_capacity(30 + raw.len());
        h.extend_from_slice(&LOCAL.to_le_bytes());
        h.extend_from_slice(&20u16.to_le_bytes());
        h.extend_from_slice(&flags.to_le_bytes());
        h.extend_from_slice(&0u16.to_le_bytes()); // store
        h.extend_from_slice(&time.to_le_bytes());
        h.extend_from_slice(&date.to_le_bytes());
        h.extend_from_slice(&0u32.to_le_bytes()); // crc -> descriptor
        h.extend_from_slice(&0u32.to_le_bytes());
        h.extend_from_slice(&0u32.to_le_bytes());
        h.extend_from_slice(&(raw.len() as u16).to_le_bytes());
        h.extend_from_slice(&0u16.to_le_bytes());
        h.extend_from_slice(raw);
        self.put(&h)?;

        let mut buf = vec![0u8; 64 * 1024];
        let mut crc = 0u32;
        let mut written = 0u64;
        loop {
            let n = reader.read(&mut buf)?;
            if n == 0 {
                break;
            }
            crc = crc32(crc, &buf[..n]);
            written += n as u64;
            if written > u32::MAX as u64 {
                return Err(zip_err("archivo de más de 4 GB, descargalo por separado"));
            }
            self.put(&buf[..n])?;
        }
        let size = written as u32;

        let mut d = Vec::with_capacity(16);
        d.extend_from_slice(&DESC.to_le_bytes());
        d.extend_from_slice(&crc.to_le_bytes());
        d.extend_from_slice(&size.to_le_bytes());
        d.extend_from_slice(&size.to_le_bytes());
        self.put(&d)?;

        self.entries.push(Entry { name, crc, size, offset, time, date });
        Ok(())
    }

    pub fn finish(mut self) -> io::Result<W> {
        let cd_start = self.offset;
        let entries = std::mem::take(&mut self.entries);
        for e in &entries {
            let raw = e.name.as_bytes();
            let mut h = Vec::with_capacity(46 + raw.len());
            h.extend_from_slice(&CENTRAL.to_le_bytes());
            h.extend_from_slice(&20u16.to_le_bytes()); // made by
            h.extend_from_slice(&20u16.to_le_bytes()); // needed
            h.extend_from_slice(&(FLAG_UTF8 | FLAG_DESC).to_le_bytes());
            h.extend_from_slice(&0u16.to_le_bytes());
            h.extend_from_slice(&e.time.to_le_bytes());
            h.extend_from_slice(&e.date.to_le_bytes());
            h.extend_from_slice(&e.crc.to_le_bytes());
            h.extend_from_slice(&e.size.to_le_bytes());
            h.extend_from_slice(&e.size.to_le_bytes());
            h.extend_from_slice(&(raw.len() as u16).to_le_bytes());
            h.extend_from_slice(&0u16.to_le_bytes()); // extra
            h.extend_from_slice(&0u16.to_le_bytes()); // comment
            h.extend_from_slice(&0u16.to_le_bytes()); // disk
            h.extend_from_slice(&0u16.to_le_bytes()); // attrs internos
            h.extend_from_slice(&(0o644u32 << 16).to_le_bytes()); // attrs externos
            h.extend_from_slice(&(e.offset as u32).to_le_bytes());
            h.extend_from_slice(raw);
            self.put(&h)?;
        }
        let cd_size = self.offset - cd_start;
        if cd_start > u32::MAX as u64 || cd_size > u32::MAX as u64 {
            return Err(zip_err("el lote supera 4 GB, elegí menos archivos"));
        }
        let mut end = Vec::with_capacity(22);
        end.extend_from_slice(&EOCD.to_le_bytes());
        end.extend_from_slice(&0u16.to_le_bytes());
        end.extend_from_slice(&0u16.to_le_bytes());
        end.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        end.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        end.extend_from_slice(&(cd_size as u32).to_le_bytes());
        end.extend_from_slice(&(cd_start as u32).to_le_bytes());
        end.extend_from_slice(&0u16.to_le_bytes());
        self.put(&end)?;
        self.out.flush()?;
        Ok(self.out)
    }
}

/// Marca de tiempo compacta en UTC: "20240601-1832".
pub fn stamp(secs: u64) -> String {
    let (y, mo, d) = civil((secs / 86_400) as i64);
    let rem = secs % 86_400;
    format!("{y:04}{mo:02}{d:02}-{:02}{:02}", rem / 3600, (rem % 3600) / 60)
}

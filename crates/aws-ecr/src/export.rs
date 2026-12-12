//! An image of the registry written as an archive a container engine loads (`POST /images/load`), so a service that runs images
//! (ECS's tasks) hands the engine an image pushed here without the engine reaching the registry over the network.
//!
//! The archive is what `docker save` writes since Docker 25: an OCI image layout (`oci-layout`, `index.json`, `blobs/sha256/...`)
//! with Docker's `manifest.json` beside it, so both the classic image store and containerd's load it. One platform's manifest is
//! written: from an index, the one for the engine's platform (else the first).

use std::io::{Read, Write};
use std::path::Path;

use doze_oci_registry::{Method, Request};
use serde_json::{Value, json};

use crate::store::Reg;
use crate::uri::{ImageRef, Reference};

/// Every manifest type a pull accepts.
const ACCEPT: &str = "application/vnd.oci.image.index.v1+json, application/vnd.oci.image.manifest.v1+json, application/vnd.docker.distribution.manifest.list.v2+json, application/vnd.docker.distribution.manifest.v2+json";

/// A manifest as the registry answered it.
struct Got {
    bytes: Vec<u8>,
    media_type: String,
    digest: String,
}

/// Writes the archive of `image` (for `platform`, `linux/arm64`) to `out`, the image named `name` in it. Blocking. `Ok(false)` when
/// the registry does not hold it.
///
/// # Errors
/// The registry's store could not be read, or the archive written.
pub(crate) fn write(
    reg: &Reg,
    image: &ImageRef,
    platform: &str,
    name: &str,
    out: &Path,
) -> Result<bool, String> {
    let reference = match &image.reference {
        Some(Reference::Tag(t)) => t.clone(),
        Some(Reference::Digest(d)) => d.clone(),
        None => "latest".to_owned(),
    };
    let Some(top) = manifest(reg, &image.repository, &reference) else {
        return Ok(false);
    };
    let chosen = if is_index(&top) {
        let Some(digest) = pick(&top, platform) else {
            return Ok(false);
        };
        match manifest(reg, &image.repository, &digest) {
            Some(m) => m,
            None => return Ok(false),
        }
    } else {
        top
    };
    let doc: Value = serde_json::from_slice(&chosen.bytes).map_err(|e| e.to_string())?;
    let config = doc
        .pointer("/config/digest")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let layers: Vec<String> = doc
        .get("layers")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|l| l.get("digest").and_then(Value::as_str).map(str::to_owned))
                .collect()
        })
        .unwrap_or_default();
    let file = std::fs::File::create(out).map_err(|e| format!("{}: {e}", out.display()))?;
    let mut tar = Tar(std::io::BufWriter::new(file));
    for digest in std::iter::once(&config).chain(&layers) {
        blob(reg, &image.repository, digest, &mut tar)?;
    }
    tar.entry(&path_of(&chosen.digest), &chosen.bytes)?;
    let tag = name
        .rsplit_once(':')
        .filter(|(r, _)| !r.ends_with('/'))
        .map_or("latest", |(_, t)| t);
    let index = json!({
        "schemaVersion": 2, "mediaType": "application/vnd.oci.image.index.v1+json",
        "manifests": [{"mediaType": chosen.media_type, "digest": chosen.digest, "size": chosen.bytes.len(),
            "annotations": {"io.containerd.image.name": name, "org.opencontainers.image.ref.name": tag}}],
    });
    let docker = json!([{"Config": path_of(&config), "RepoTags": [name], "Layers": layers.iter().map(|l| path_of(l)).collect::<Vec<_>>()}]);
    tar.entry("oci-layout", br#"{"imageLayoutVersion":"1.0.0"}"#)?;
    tar.entry("index.json", index.to_string().as_bytes())?;
    tar.entry("manifest.json", docker.to_string().as_bytes())?;
    tar.finish()?;
    Ok(true)
}

fn path_of(digest: &str) -> String {
    format!("blobs/{}", digest.replacen(':', "/", 1))
}

fn is_index(m: &Got) -> bool {
    m.media_type.contains("index") || m.media_type.contains("manifest.list")
}

/// The digest of the index's manifest for `platform` (`linux/arm64`), else its first.
fn pick(index: &Got, platform: &str) -> Option<String> {
    let doc: Value = serde_json::from_slice(&index.bytes).ok()?;
    let list = doc.get("manifests")?.as_array()?;
    let want = norm(platform.rsplit('/').next().unwrap_or(platform));
    let arch = |m: &Value| {
        norm(
            m.pointer("/platform/architecture")
                .and_then(Value::as_str)
                .unwrap_or_default(),
        )
        .to_owned()
    };
    let found = list
        .iter()
        .find(|m| arch(m) == want)
        .or_else(|| list.first())?;
    found.get("digest")?.as_str().map(str::to_owned)
}

fn norm(arch: &str) -> &str {
    match arch {
        "aarch64" | "arm64" => "arm64",
        "x86_64" | "amd64" => "amd64",
        other => other,
    }
}

fn manifest(reg: &Reg, repo: &str, reference: &str) -> Option<Got> {
    let response = reg.handle(
        Request::new(Method::Get, &format!("/v2/{repo}/manifests/{reference}"))
            .header("Accept", ACCEPT),
    );
    if response.status != 200 {
        return None;
    }
    let media_type = response
        .header("Content-Type")
        .unwrap_or_default()
        .to_owned();
    let digest = response
        .header("Docker-Content-Digest")
        .unwrap_or_default()
        .to_owned();
    let mut bytes = Vec::new();
    response.body.into_reader().read_to_end(&mut bytes).ok()?;
    Some(Got {
        bytes,
        media_type,
        digest,
    })
}

/// Copies a blob into the archive as it is read.
fn blob(reg: &Reg, repo: &str, digest: &str, tar: &mut Tar<impl Write>) -> Result<(), String> {
    let response = reg.handle(Request::new(
        Method::Get,
        &format!("/v2/{repo}/blobs/{digest}"),
    ));
    if response.status != 200 {
        return Err(format!("the registry has no blob {digest} in {repo}"));
    }
    let size = response.body.len();
    tar.stream(&path_of(digest), size, &mut response.body.into_reader())
}

/// A tar archive (ustar), written as it goes.
struct Tar<W: Write>(W);

impl<W: Write> Tar<W> {
    fn header(&mut self, name: &str, size: u64) -> Result<(), String> {
        let mut h = [0_u8; 512];
        let put = |h: &mut [u8; 512], at: usize, text: &[u8]| {
            for (i, b) in text.iter().enumerate() {
                if let Some(slot) = h.get_mut(at + i) {
                    *slot = *b;
                }
            }
        };
        if name.len() > 100 {
            return Err(format!("{name}: a name longer than 100 bytes"));
        }
        put(&mut h, 0, name.as_bytes());
        put(&mut h, 100, b"0000644\0");
        put(&mut h, 108, b"0000000\0");
        put(&mut h, 116, b"0000000\0");
        put(&mut h, 124, format!("{size:011o}\0").as_bytes());
        put(&mut h, 136, b"00000000000\0");
        put(&mut h, 148, b"        ");
        put(&mut h, 156, b"0");
        put(&mut h, 257, b"ustar\0");
        put(&mut h, 263, b"00");
        let sum: u32 = h.iter().map(|b| u32::from(*b)).sum();
        put(&mut h, 148, format!("{sum:06o}\0 ").as_bytes());
        self.0.write_all(&h).map_err(|e| e.to_string())
    }

    fn pad(&mut self, size: u64) -> Result<(), String> {
        let rest = (512 - size % 512) % 512;
        let zeros = [0_u8; 512];
        self.0
            .write_all(
                zeros
                    .get(..usize::try_from(rest).unwrap_or(0))
                    .unwrap_or_default(),
            )
            .map_err(|e| e.to_string())
    }

    fn entry(&mut self, name: &str, bytes: &[u8]) -> Result<(), String> {
        self.header(name, bytes.len() as u64)?;
        self.0.write_all(bytes).map_err(|e| e.to_string())?;
        self.pad(bytes.len() as u64)
    }

    fn stream(&mut self, name: &str, size: u64, from: &mut dyn Read) -> Result<(), String> {
        self.header(name, size)?;
        let copied = std::io::copy(&mut from.take(size), &mut self.0).map_err(|e| e.to_string())?;
        if copied != size {
            return Err(format!("{name}: {copied} of {size} bytes read"));
        }
        self.pad(size)
    }

    fn finish(mut self) -> Result<(), String> {
        self.0.write_all(&[0_u8; 1024]).map_err(|e| e.to_string())?;
        self.0.flush().map_err(|e| e.to_string())
    }
}

/// The files of a ustar archive, by name (for the tests).
#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
pub(crate) fn untar(bytes: &[u8]) -> Vec<(String, Vec<u8>)> {
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(header) = bytes.get(at..at + 512) {
        if header.iter().all(|b| *b == 0) {
            break;
        }
        let name = String::from_utf8_lossy(&header[..100])
            .trim_end_matches('\0')
            .to_owned();
        let size_text = String::from_utf8_lossy(&header[124..136])
            .trim_matches(|c: char| c == '\0' || c == ' ')
            .to_owned();
        let size = usize::from_str_radix(&size_text, 8).unwrap();
        out.push((name, bytes[at + 512..at + 512 + size].to_vec()));
        at += 512 + size.div_ceil(512) * 512;
    }
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    #[test]
    fn a_tar_header_is_ustar_with_its_checksum() {
        let mut out = Vec::new();
        let mut t = Tar(&mut out);
        t.entry("a.txt", b"hi").unwrap();
        t.finish().unwrap();
        assert_eq!(out.len(), 512 + 512 + 1024);
        assert_eq!(&out[257..262], b"ustar");
        let mut h = out[..512].to_vec();
        let stored = u32::from_str_radix(std::str::from_utf8(&h[148..154]).unwrap(), 8).unwrap();
        h[148..156].copy_from_slice(b"        ");
        assert_eq!(stored, h.iter().map(|b| u32::from(*b)).sum::<u32>());
        assert_eq!(&out[512..514], b"hi");
    }
}

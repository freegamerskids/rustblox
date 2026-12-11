//! Kind-directed decoding, including the kind-to-format table.

use std::path::Path;

use crate::error::{LoadError, too_large};
use crate::hash::MAX_ASSET_BYTES;
use crate::{Artifact, AssetKind, container, image, mesh};

pub(crate) fn decode(
    kind: AssetKind,
    bytes: &[u8],
    path_hint: Option<&Path>,
    content_dir: Option<&Path>,
) -> Result<Artifact, LoadError> {
    if bytes.len() as u64 > MAX_ASSET_BYTES {
        return Err(too_large("asset is larger than 512 MiB"));
    }
    let extension = path_hint
        .and_then(Path::extension)
        .and_then(|extension| extension.to_str());
    match kind {
        AssetKind::Image => image::decode_image(bytes, extension).map(Artifact::Image),
        AssetKind::Mesh => mesh::decode_mesh(bytes, path_hint, content_dir).map(Artifact::Mesh),
        AssetKind::Audio => crate::audio::decode_audio(bytes).map(Artifact::Audio),
        AssetKind::Animation => container::parse(bytes).map(Artifact::Animation),
        AssetKind::Model => container::parse(bytes).map(Artifact::Model),
    }
}

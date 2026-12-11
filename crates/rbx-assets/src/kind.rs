//! The five asset kinds understood by the local store.

/// The decoded value kind of an asset.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum AssetKind {
    /// Width, height and RGBA8 pixels.
    Image,
    /// Indexed triangle geometry normalised to the unit box.
    Mesh,
    /// Interleaved `f32` PCM.
    Audio,
    /// A validated `KeyframeSequence` container, passed through.
    Animation,
    /// A validated model container, passed through.
    Model,
}

impl AssetKind {
    /// Every kind, in cache-budget order.
    pub const ALL: [Self; 5] = [
        Self::Image,
        Self::Mesh,
        Self::Audio,
        Self::Animation,
        Self::Model,
    ];

    /// The manifest spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Image => "image",
            Self::Mesh => "mesh",
            Self::Audio => "audio",
            Self::Animation => "animation",
            Self::Model => "model",
        }
    }

    /// Parses a manifest kind string.
    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.as_str() == text)
    }

    /// A dense index, used for per-kind cache budgets.
    pub fn index(self) -> usize {
        match self {
            Self::Image => 0,
            Self::Mesh => 1,
            Self::Audio => 2,
            Self::Animation => 3,
            Self::Model => 4,
        }
    }
}

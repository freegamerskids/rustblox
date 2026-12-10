//! The backend-facing renderer interface.
//!
//! This trait is the seam for render backends: it consumes the immutable
//! [`RenderSnapshot`] and never reads the `DataModel`. The default-on `gpu`
//! feature provides a wgpu backend that consumes the same snapshot with its
//! own explicit target, so it exposes extra entry points rather than
//! implementing this trait.

use crate::scene::RenderSnapshot;

/// A renderer that draws one immutable frame snapshot.
pub trait RenderBackend {
    /// The backend's typed error.
    type Error: std::error::Error;

    /// Draws a frame. The snapshot is immutable and may be shared.
    fn render_frame(&mut self, snapshot: &RenderSnapshot) -> Result<(), Self::Error>;
}

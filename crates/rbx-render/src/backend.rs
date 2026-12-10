//! The backend-facing renderer interface.
//!
//! A GPU backend is a later task. This trait is the seam: it consumes the
//! immutable [`RenderSnapshot`] and never reads the
//! `DataModel`.

use crate::scene::RenderSnapshot;

/// A renderer that draws one immutable frame snapshot.
pub trait RenderBackend {
    /// The backend's typed error.
    type Error: std::error::Error;

    /// Draws a frame. The snapshot is immutable and may be shared.
    fn render_frame(&mut self, snapshot: &RenderSnapshot) -> Result<(), Self::Error>;
}

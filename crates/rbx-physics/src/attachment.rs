//! Attachment frames used by constraints.
//!
//! An attachment is a frame rigidly attached to a part. Its world frame is
//! `part.CFrame * attachment.CFrame`, exactly as the engine derives
//! `Attachment.WorldCFrame` from the owning part and the attachment's local
//! `CFrame`. `Bone` is accepted by constraints in the same way; this crate
//! models both with [`Attachment`].

use rbx_math::CFrame;

use crate::part::PartId;

/// A stable attachment identifier, allocated in creation order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct AttachmentId(u32);

impl AttachmentId {
    /// Wraps a raw id.
    pub const fn from_raw(raw: u32) -> Self {
        Self(raw)
    }

    /// The raw numeric id.
    pub const fn raw(self) -> u32 {
        self.0
    }
}

/// A frame attached to a part.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Attachment {
    pub(crate) id: AttachmentId,
    pub(crate) part: PartId,
    pub(crate) cframe: CFrame,
}

impl Attachment {
    pub(crate) const fn new(id: AttachmentId, part: PartId, cframe: CFrame) -> Self {
        Self { id, part, cframe }
    }

    /// The attachment's id.
    pub fn id(&self) -> AttachmentId {
        self.id
    }

    /// The part the attachment belongs to.
    pub fn part(&self) -> PartId {
        self.part
    }

    /// The attachment's frame relative to its part.
    pub fn cframe(&self) -> CFrame {
        self.cframe
    }

    /// The attachment's world frame when the part is at `part_cframe`.
    pub fn world_cframe(&self, part_cframe: CFrame) -> CFrame {
        part_cframe * self.cframe
    }
}

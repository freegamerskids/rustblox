//! Rigid joints between parts.

use rbx_math::CFrame;

use crate::part::PartId;

/// A stable joint identifier, allocated in creation order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct JointId(u32);

impl JointId {
    /// Wraps a raw id.
    pub const fn from_raw(raw: u32) -> Self {
        Self(raw)
    }

    /// The raw numeric id.
    pub const fn raw(self) -> u32 {
        self.0
    }
}

/// The classes that form a rigid assembly with their links.
///
/// Every variant is a rigid link for assembly purposes; the solver later
/// distinguishes the ones with degrees of freedom.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum JointKind {
    /// `Weld`: `Part1.CFrame = Part0.CFrame * C0 * C1⁻¹`.
    #[default]
    Weld,
    /// `WeldConstraint`: preserves the relative frame recorded at creation.
    WeldConstraint,
    /// `Motor`: a weld with a joint angle applied by the solver.
    Motor,
    /// `Motor6D`: a weld with the extra `Transform` frame.
    Motor6D,
    /// `RigidConstraint`: zero relative offset between two attachments.
    RigidConstraint,
    /// Legacy `Snap`: treated as a weld.
    Snap,
    /// Legacy `Glue`: treated as a weld.
    Glue,
}

impl JointKind {
    /// Every rigid joint kind.
    pub const ALL: [JointKind; 7] = [
        JointKind::Weld,
        JointKind::WeldConstraint,
        JointKind::Motor,
        JointKind::Motor6D,
        JointKind::RigidConstraint,
        JointKind::Snap,
        JointKind::Glue,
    ];

    /// Whether the kind is rigid. All kinds in this revision are.
    pub fn is_rigid(self) -> bool {
        true
    }

    /// Whether the kind records a relative frame when it is created.
    pub fn records_relative_frame(self) -> bool {
        matches!(self, JointKind::WeldConstraint | JointKind::RigidConstraint)
    }
}

/// A description of a joint to add to a world.
#[derive(Debug, Clone)]
pub struct JointDesc {
    /// The joint class.
    pub kind: JointKind,
    /// First linked part.
    pub part0: PartId,
    /// Second linked part.
    pub part1: PartId,
    /// Whether the joint is enabled.
    pub enabled: bool,
    /// First joint frame for weld-family joints.
    pub c0: CFrame,
    /// Second joint frame for weld-family joints.
    pub c1: CFrame,
    /// The animated transform of a `Motor6D`.
    pub transform: CFrame,
    /// Recorded relative frame for `WeldConstraint`/`RigidConstraint`; when
    /// absent the world records the current relative pose.
    pub recorded_offset: Option<CFrame>,
}

impl JointDesc {
    /// A joint of `kind` between two parts with identity frames.
    pub fn new(kind: JointKind, part0: PartId, part1: PartId) -> Self {
        Self {
            kind,
            part0,
            part1,
            enabled: true,
            c0: CFrame::IDENTITY,
            c1: CFrame::IDENTITY,
            transform: CFrame::IDENTITY,
            recorded_offset: None,
        }
    }
}

/// A joint in a world.
#[derive(Debug, Clone)]
pub struct Joint {
    pub(crate) id: JointId,
    pub(crate) kind: JointKind,
    pub(crate) part0: PartId,
    pub(crate) part1: PartId,
    pub(crate) enabled: bool,
    pub(crate) c0: CFrame,
    pub(crate) c1: CFrame,
    pub(crate) transform: CFrame,
    pub(crate) recorded_offset: CFrame,
    pub(crate) active: bool,
}

impl Joint {
    /// The joint's id.
    pub fn id(&self) -> JointId {
        self.id
    }

    /// The joint class.
    pub fn kind(&self) -> JointKind {
        self.kind
    }

    /// The first linked part.
    pub fn part0(&self) -> PartId {
        self.part0
    }

    /// The second linked part.
    pub fn part1(&self) -> PartId {
        self.part1
    }

    /// Whether the joint is enabled.
    pub fn enabled(&self) -> bool {
        self.enabled
    }

    /// Whether the joint currently contributes to an assembly.
    pub fn active(&self) -> bool {
        self.active
    }

    /// The first joint frame.
    pub fn c0(&self) -> CFrame {
        self.c0
    }

    /// The second joint frame.
    pub fn c1(&self) -> CFrame {
        self.c1
    }

    /// The `Motor6D` transform.
    pub fn transform(&self) -> CFrame {
        self.transform
    }

    /// The recorded relative frame for recorded-frame joints.
    pub fn recorded_offset(&self) -> CFrame {
        self.recorded_offset
    }

    /// The other endpoint of the joint.
    pub fn other(&self, part: PartId) -> Option<PartId> {
        if part == self.part0 {
            Some(self.part1)
        } else if part == self.part1 {
            Some(self.part0)
        } else {
            None
        }
    }

    /// The pose of the far endpoint when the near endpoint is at `placed` and
    /// is `part0`.
    pub(crate) fn posed_other(&self, placed: CFrame, placed_is_part0: bool) -> CFrame {
        match self.kind {
            JointKind::Weld | JointKind::Motor | JointKind::Snap | JointKind::Glue => {
                if placed_is_part0 {
                    placed * self.c0 * self.c1.inverse()
                } else {
                    placed * self.c1 * self.c0.inverse()
                }
            }
            JointKind::Motor6D => {
                if placed_is_part0 {
                    placed * self.c0 * self.transform * self.c1.inverse()
                } else {
                    placed * self.c1 * self.transform.inverse() * self.c0.inverse()
                }
            }
            JointKind::WeldConstraint | JointKind::RigidConstraint => {
                if placed_is_part0 {
                    placed * self.recorded_offset
                } else {
                    placed * self.recorded_offset.inverse()
                }
            }
        }
    }
}

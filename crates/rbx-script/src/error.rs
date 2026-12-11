//! Host-side error and diagnostic records.

use std::error::Error;
use std::fmt;

use rbx_dom::DomError;

/// A failure of the script host's Rust API.
///
/// Errors raised inside Luau are ordinary Luau errors (usually strings). This
/// type covers the public Rust surface and the internal typed error paths that
/// are converted to Luau errors at the boundary.
#[derive(Debug, Clone, PartialEq)]
pub enum ScriptError {
    /// A class name is not in the metadata database.
    UnknownClass(String),
    /// The class exists but cannot be constructed.
    NotCreatable(String),
    /// A property or member does not exist on the instance.
    UnknownMember {
        /// The instance's class.
        class: String,
        /// The member that was requested.
        member: String,
    },
    /// A property is not readable or writable from a game script.
    ReadOnlyProperty(String),
    /// The current script identity may not access the member.
    NotPermitted {
        /// The instance's class.
        class: String,
        /// The member that was requested.
        member: String,
    },
    /// A property write has the wrong value type.
    InvalidPropertyType {
        /// Property name.
        property: String,
        /// Expected description.
        expected: &'static str,
    },
    /// An argument has the wrong type.
    InvalidArgument {
        /// Member or function name.
        member: &'static str,
        /// Position, one-based.
        position: usize,
        /// Expected description.
        expected: &'static str,
    },
    /// A host value type has no Luau bridge yet.
    DatatypeNotBridged(String),
    /// The instance tree rejected the operation.
    Dom(DomError),
    /// A requester reached a module that is already on its require stack.
    RecursiveRequire,
    /// A module did not return exactly one value.
    ModuleArity,
    /// The target is not a live `ModuleScript`.
    NotAModule,
    /// A string require path is malformed or does not resolve.
    InvalidRequirePath(String),
    /// The operation is only available to scripts under an `Actor`.
    RequiresActor,
    /// The operation is not available on this context kind.
    WrongContext(&'static str),
    /// A thread cannot be resumed or cancelled in its current state.
    InvalidThreadState(&'static str),
    /// The re-entrancy depth limit was exceeded.
    Reentrancy,
    /// A Luau API call failed.
    Lua(String),
    /// A Luau value cannot be converted to a property value.
    UnsupportedValue(String),
    /// A world query or derived physics property failed.
    WorldQuery(crate::WorldQueryError),
    /// The network service rejected a remote operation.
    Network(crate::NetworkError),
    /// The character or player service rejected an operation.
    Character(crate::CharacterError),
}

impl fmt::Display for ScriptError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownClass(class) => write!(formatter, "{class} is not a valid class"),
            Self::NotCreatable(class) => write!(formatter, "{class} cannot be created"),
            Self::UnknownMember { class, member } => {
                write!(formatter, "{member} is not a valid member of {class}")
            }
            Self::ReadOnlyProperty(property) => {
                write!(formatter, "property {property} is read-only here")
            }
            Self::NotPermitted { class, member } => {
                write!(
                    formatter,
                    "The current thread cannot access '{member}' (lacking capability) on {class}"
                )
            }
            Self::InvalidPropertyType { property, expected } => {
                write!(formatter, "property {property} expects {expected}")
            }
            Self::InvalidArgument {
                member,
                position,
                expected,
            } => write!(
                formatter,
                "invalid argument #{position} to '{member}' ({expected} expected)"
            ),
            Self::DatatypeNotBridged(datatype) => {
                write!(formatter, "datatype not yet bridged: {datatype}")
            }
            Self::Dom(error) => write!(formatter, "{error}"),
            Self::RecursiveRequire => {
                formatter.write_str("Requested module was required recursively")
            }
            Self::ModuleArity => {
                formatter.write_str("Module code did not return exactly one value")
            }
            Self::NotAModule => formatter.write_str("require expects a ModuleScript"),
            Self::InvalidRequirePath(path) => write!(formatter, "invalid require path: {path}"),
            Self::RequiresActor => {
                formatter.write_str("the script must descend from an Actor for this operation")
            }
            Self::WrongContext(message) => formatter.write_str(message),
            Self::InvalidThreadState(message) => formatter.write_str(message),
            Self::Reentrancy => formatter.write_str("Maximum re-entrancy depth (10) exceeded"),
            Self::Lua(message) => formatter.write_str(message),
            Self::UnsupportedValue(message) => {
                write!(formatter, "unsupported value: {message}")
            }
            Self::WorldQuery(error) => write!(formatter, "{error}"),
            Self::Network(error) => write!(formatter, "{error}"),
            Self::Character(error) => write!(formatter, "{error}"),
        }
    }
}

impl Error for ScriptError {}

impl From<ScriptError> for mlua::Error {
    fn from(error: ScriptError) -> Self {
        mlua::Error::RuntimeError(error.to_string())
    }
}

impl From<mlua::Error> for ScriptError {
    fn from(error: mlua::Error) -> Self {
        Self::Lua(error.to_string())
    }
}

impl From<DomError> for ScriptError {
    fn from(error: DomError) -> Self {
        Self::Dom(error)
    }
}

impl From<crate::CharacterError> for ScriptError {
    fn from(error: crate::CharacterError) -> Self {
        Self::Character(error)
    }
}

/// Converts host results into mlua results inside Luau-facing closures.
pub(crate) trait IntoLuaResult<T> {
    /// Convert the error to a Luau runtime error.
    fn lua(self) -> Result<T, mlua::Error>;
}

impl<T> IntoLuaResult<T> for Result<T, ScriptError> {
    fn lua(self) -> Result<T, mlua::Error> {
        self.map_err(mlua::Error::from)
    }
}

impl<T> IntoLuaResult<T> for Result<T, DomError> {
    fn lua(self) -> Result<T, mlua::Error> {
        self.map_err(|error| mlua::Error::RuntimeError(error.to_string()))
    }
}

/// The kind of a captured host output line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OutputKind {
    /// A `print` line.
    Print,
    /// A `warn` line.
    Warn,
}

/// One captured `print` or `warn` record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutputRecord {
    /// Which output function produced the record.
    pub kind: OutputKind,
    /// The joined text, without a trailing newline.
    pub text: String,
}

/// One uncaught-error report.
#[derive(Debug, Clone, PartialEq)]
pub struct ErrorRecord {
    /// The error message. For string errors this is the message itself; other
    /// error objects are converted with `tostring`.
    pub message: String,
    /// The stack trace captured at the error point. Never empty.
    pub trace: String,
    /// The `LuaSourceContainer` whose chunk was executing, if known.
    pub script: Option<rbx_dom::Instance>,
}

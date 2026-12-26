#[allow(dead_code, unused_imports, non_snake_case, clippy::all)]
pub mod generated {
    include!(concat!(env!("OUT_DIR"), "/flatbuffers/mod.rs"));
}

pub use flatbuffers::InvalidFlatbuffer;
pub use generated::kineto::{
    root_as_document, AnimatedPropertyKind, Animation, Bone, BoneWeight, Color, Constraint,
    ConstraintKind, Document, IkChain,
    IkSolverKind, IkTarget, InputBinding, InputKind, KFKeyframe, KFTrack,
    KeyframeInterpolationKind, ListenerActionKind, ListenerEventKind, LoopMode, Node, SMLayer,
    SMListener, SMState, SMTransition, StateMachine, StateMachineInput, Transform,
    TransitionCondition, TransitionConditionKind, DOCUMENT_IDENTIFIER,
};

mod validate;
pub use validate::validate;

/// The newest `Document.version` this engine reads. Raise it together with the
/// exporter's `documentVersionFor` when the engine learns a new version.
pub const NEWEST_READABLE_VERSION: u16 = 2;

/// Why a `.kvk` cannot be played.
#[derive(Debug, Clone, PartialEq)]
pub enum LoadError {
    /// The bytes are not a well-formed `.kvk`.
    Malformed(InvalidFlatbuffer),
    /// The file is well-formed but asks for something no document can mean,
    /// such as a bone that is its own ancestor.
    Invalid(String),
    /// The file says it needs a newer runtime. Playing it anyway would leave
    /// out whatever this engine does not know, without telling anyone.
    NewerVersion(u16),
}

impl std::fmt::Display for LoadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Malformed(error) => write!(f, "not a valid .kvk file: {error}"),
            Self::Invalid(reason) => write!(f, "damaged .kvk file: {reason}"),
            Self::NewerVersion(version) => write!(
                f,
                "this .kvk file has version {version}, but this Kineto runtime reads up to \
                 version {NEWEST_READABLE_VERSION}; update the Kineto runtime"
            ),
        }
    }
}

impl std::error::Error for LoadError {}

impl From<InvalidFlatbuffer> for LoadError {
    fn from(error: InvalidFlatbuffer) -> Self {
        Self::Malformed(error)
    }
}

/// Parse `.kvk` bytes into a `Document`. Zero-copy — caller owns the byte slice.
///
/// Checks the structure only, so every access is in bounds. What the values
/// mean is checked by [`validate`], which [`crate::player::KinetoPlayer::load`]
/// runs as well.
pub fn load(bytes: &[u8]) -> Result<Document<'_>, InvalidFlatbuffer> {
    // FlatBuffers lets many places share one table, so a small file can
    // describe a huge document. The exporter shares only small pieces, which
    // keeps a real file well inside a multiple of its own size.
    let options = flatbuffers::VerifierOptions {
        max_apparent_size: bytes.len().saturating_mul(32).saturating_add(1 << 20),
        ..Default::default()
    };
    generated::kineto::root_as_document_with_opts(&options, bytes)
}

/// `bytes` that [`load`] has accepted before, as a `Document`, without paying
/// for the check again.
///
/// # Safety
///
/// `load` must have returned `Ok` for exactly these bytes.
pub(crate) unsafe fn reopen(bytes: &[u8]) -> Document<'_> {
    unsafe { generated::kineto::root_as_document_unchecked(bytes) }
}

/// All errors that can occur in justpdf-core.
#[derive(Debug, thiserror::Error)]
pub enum JustPdfError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("not a PDF file")]
    NotPdf,

    #[error("unexpected end of file at offset {offset}")]
    UnexpectedEof { offset: usize },

    #[error("invalid token at offset {offset}: {detail}")]
    InvalidToken { offset: usize, detail: String },

    #[error("invalid xref at offset {offset}: {detail}")]
    InvalidXref { offset: usize, detail: String },

    #[error("object not found: {obj_num} {gen_num} R")]
    ObjectNotFound { obj_num: u32, gen_num: u16 },

    #[error("stream decode error ({filter}): {detail}")]
    StreamDecode { filter: String, detail: String },

    #[error("decoded size limit exceeded ({filter}): more than {limit} bytes")]
    DecodeLimitExceeded { filter: String, limit: usize },

    #[error("circular reference detected at object {obj_num} {gen_num}")]
    CircularReference { obj_num: u32, gen_num: u16 },

    #[error("visit or nesting limit exceeded at object {obj_num} {gen_num}")]
    LimitExceeded { obj_num: u32, gen_num: u16 },

    #[error("page index {index} out of range (document has {count} pages)")]
    PageOutOfRange { index: usize, count: usize },

    #[error("unsupported PDF version: {version}")]
    UnsupportedVersion { version: String },

    #[error("invalid object definition at offset {offset}: {detail}")]
    InvalidObject { offset: usize, detail: String },

    #[error("startxref not found")]
    StartXrefNotFound,

    #[error("trailer not found")]
    TrailerNotFound,

    #[error("annotation error: {detail}")]
    AnnotationError { detail: String },

    #[error("form error: {detail}")]
    FormError { detail: String },

    #[error("encryption error: {detail}")]
    EncryptionError { detail: String },

    #[error("incorrect password")]
    IncorrectPassword,

    #[error("unsupported encryption: {detail}")]
    UnsupportedEncryption { detail: String },

    #[error("document is encrypted, call authenticate() first")]
    EncryptedDocument,

    #[error(
        "document is signed and its /SigFlags has AppendOnly set: a full rewrite invalidates its signatures (opt in with allow_invalidating_signatures)"
    )]
    SignedDocument,

    #[error(
        "redactions were applied: an incremental save keeps the erased content in the file's earlier revision (write it with a full save, build or save)"
    )]
    RedactionsApplied,

    #[error("signature error: {detail}")]
    SignatureError { detail: String },

    #[error("outline error: {detail}")]
    OutlineError { detail: String },

    #[error("embedded file error: {detail}")]
    EmbeddedFileError { detail: String },

    #[error("optional content error: {detail}")]
    OptionalContentError { detail: String },

    #[error("repair error: {detail}")]
    RepairError { detail: String },

    #[error("font error: {detail}")]
    FontError { detail: String },

    #[error("image cannot be embedded: {detail}")]
    InvalidImage { detail: String },

    #[error("nothing to merge: no page was added")]
    EmptyMerge,

    #[error("merge input {index}: {source}")]
    MergeInput {
        /// Position among everything added, counted from 0.
        index: usize,
        source: Box<JustPdfError>,
    },
}

pub type Result<T> = std::result::Result<T, JustPdfError>;

impl JustPdfError {
    /// A copy of this error, for a variant that carries only data. `None`
    /// for `Io` and `CircularReference`.
    pub(crate) fn rebuilt(&self) -> Option<JustPdfError> {
        use JustPdfError::*;
        Some(match self {
            Io(_) | CircularReference { .. } => return None,
            NotPdf => NotPdf,
            UnexpectedEof { offset } => UnexpectedEof { offset: *offset },
            InvalidToken { offset, detail } => InvalidToken {
                offset: *offset,
                detail: detail.clone(),
            },
            InvalidXref { offset, detail } => InvalidXref {
                offset: *offset,
                detail: detail.clone(),
            },
            ObjectNotFound { obj_num, gen_num } => ObjectNotFound {
                obj_num: *obj_num,
                gen_num: *gen_num,
            },
            StreamDecode { filter, detail } => StreamDecode {
                filter: filter.clone(),
                detail: detail.clone(),
            },
            DecodeLimitExceeded { filter, limit } => DecodeLimitExceeded {
                filter: filter.clone(),
                limit: *limit,
            },
            LimitExceeded { obj_num, gen_num } => LimitExceeded {
                obj_num: *obj_num,
                gen_num: *gen_num,
            },
            PageOutOfRange { index, count } => PageOutOfRange {
                index: *index,
                count: *count,
            },
            UnsupportedVersion { version } => UnsupportedVersion {
                version: version.clone(),
            },
            InvalidObject { offset, detail } => InvalidObject {
                offset: *offset,
                detail: detail.clone(),
            },
            StartXrefNotFound => StartXrefNotFound,
            TrailerNotFound => TrailerNotFound,
            AnnotationError { detail } => AnnotationError {
                detail: detail.clone(),
            },
            FormError { detail } => FormError {
                detail: detail.clone(),
            },
            EncryptionError { detail } => EncryptionError {
                detail: detail.clone(),
            },
            IncorrectPassword => IncorrectPassword,
            UnsupportedEncryption { detail } => UnsupportedEncryption {
                detail: detail.clone(),
            },
            EncryptedDocument => EncryptedDocument,
            SignedDocument => SignedDocument,
            RedactionsApplied => RedactionsApplied,
            SignatureError { detail } => SignatureError {
                detail: detail.clone(),
            },
            OutlineError { detail } => OutlineError {
                detail: detail.clone(),
            },
            EmbeddedFileError { detail } => EmbeddedFileError {
                detail: detail.clone(),
            },
            OptionalContentError { detail } => OptionalContentError {
                detail: detail.clone(),
            },
            RepairError { detail } => RepairError {
                detail: detail.clone(),
            },
            FontError { detail } => FontError {
                detail: detail.clone(),
            },
            InvalidImage { detail } => InvalidImage {
                detail: detail.clone(),
            },
            EmptyMerge => EmptyMerge,
            MergeInput { index, source } => MergeInput {
                index: *index,
                source: Box::new(source.rebuilt()?),
            },
        })
    }
}

const PREVIEW_LEN: usize = 40;

pub(crate) fn preview_bytes(data: &[u8]) -> String {
    let shown: String = data
        .iter()
        .take(PREVIEW_LEN)
        .map(|&b| {
            if b.is_ascii_graphic() || b == b' ' {
                b as char
            } else {
                '.'
            }
        })
        .collect();
    if data.len() > PREVIEW_LEN {
        format!("{shown}...")
    } else {
        shown
    }
}

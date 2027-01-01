use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::hash::Hash;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock, RwLock};

use crate::crypto;
use crate::crypto::SecurityState;
use crate::error::{JustPdfError, Result, preview_bytes};
use crate::object::{self, IndirectRef, PdfDict, PdfObject};
use crate::repair;
use crate::stream;
use crate::tokenizer::Tokenizer;
use crate::xref::{self, Xref, XrefEntry};

// ---------------------------------------------------------------------------
// PdfData: backing store abstraction (Task 1)
// ---------------------------------------------------------------------------

/// Backing store for PDF file data.
enum PdfData {
    Owned(Vec<u8>),
    #[cfg(feature = "mmap")]
    Mmap(memmap2::Mmap),
}

impl std::fmt::Debug for PdfData {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Owned(v) => f.debug_tuple("Owned").field(&v.len()).finish(),
            #[cfg(feature = "mmap")]
            Self::Mmap(m) => f.debug_tuple("Mmap").field(&m.len()).finish(),
        }
    }
}

impl PdfData {
    fn as_bytes(&self) -> &[u8] {
        match self {
            Self::Owned(v) => v,
            #[cfg(feature = "mmap")]
            Self::Mmap(m) => m,
        }
    }
}

// ---------------------------------------------------------------------------
// LruCache: bounded object cache (Task 2)
// ---------------------------------------------------------------------------

/// A simple bounded LRU cache backed by a `HashMap` and `VecDeque`.
struct LruCache<K: Eq + Hash + Clone, V> {
    map: HashMap<K, V>,
    order: VecDeque<K>,
    capacity: usize,
}

impl<K: Eq + Hash + Clone + std::fmt::Debug, V: std::fmt::Debug> std::fmt::Debug
    for LruCache<K, V>
{
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LruCache")
            .field("len", &self.map.len())
            .field("capacity", &self.capacity)
            .finish()
    }
}

impl<K: Eq + Hash + Clone, V> LruCache<K, V> {
    fn new(capacity: usize) -> Self {
        assert!(capacity > 0, "LruCache capacity must be > 0");
        Self {
            map: HashMap::with_capacity(capacity),
            order: VecDeque::with_capacity(capacity),
            capacity,
        }
    }

    /// Look up a value, promoting the key to most-recently-used.
    fn get(&mut self, key: &K) -> Option<&V> {
        if self.map.contains_key(key) {
            // Move to front (most recently used)
            self.touch(key);
            self.map.get(key)
        } else {
            None
        }
    }

    /// Insert a key-value pair. If the cache is at capacity the least-recently
    /// used entry is evicted first.
    fn insert(&mut self, key: K, value: V) {
        if self.map.contains_key(&key) {
            // Update existing entry
            self.map.insert(key.clone(), value);
            self.touch(&key);
            return;
        }
        // Evict if at capacity
        if self.map.len() >= self.capacity
            && let Some(evicted) = self.order.pop_back()
        {
            self.map.remove(&evicted);
        }
        self.order.push_front(key.clone());
        self.map.insert(key, value);
    }

    #[allow(dead_code)]
    fn contains_key(&self, key: &K) -> bool {
        self.map.contains_key(key)
    }

    fn clear(&mut self) {
        self.map.clear();
        self.order.clear();
    }

    fn len(&self) -> usize {
        self.map.len()
    }

    /// Set a new capacity. If the current size exceeds the new capacity,
    /// the least-recently used entries are evicted.
    fn set_capacity(&mut self, capacity: usize) {
        assert!(capacity > 0, "LruCache capacity must be > 0");
        self.capacity = capacity;
        while self.map.len() > self.capacity {
            if let Some(evicted) = self.order.pop_back() {
                self.map.remove(&evicted);
            }
        }
    }

    // Promote `key` to front of the order deque.
    fn touch(&mut self, key: &K) {
        if let Some(pos) = self.order.iter().position(|k| k == key) {
            self.order.remove(pos);
        }
        self.order.push_front(key.clone());
    }
}

/// Default LRU object cache capacity.
const DEFAULT_CACHE_CAPACITY: usize = 2048;

/// A parsed PDF document.
///
/// `PdfDocument` uses interior mutability (`RwLock`) for its object caches so
/// that `resolve` only requires `&self`. This makes the type `Sync` and enables
/// multi-threaded page parsing and rendering via shared references.
pub struct PdfDocument {
    /// PDF version, e.g. (1, 7) for PDF 1.7.
    pub version: (u8, u8),
    /// The merged cross-reference table.
    pub xref: Xref,
    /// Raw file data (owned or memory-mapped).
    data: PdfData,
    /// Bounded LRU cache of parsed objects (interior-mutable).
    objects: RwLock<LruCache<IndirectRef, Option<PdfObject>>>,
    /// Encryption/security state (None if document is not encrypted).
    security: Option<SecurityState>,
    /// Cache of decoded object streams by object stream number, failures
    /// included (interior-mutable).
    decoded_obj_streams: RwLock<HashMap<u32, Result<ObjStm>>>,
    header_index: OnceLock<HashMap<u32, (usize, u16)>>,
    /// Decoded font programs by font-file stream reference, failures
    /// included (interior-mutable).
    font_programs: RwLock<HashMap<IndirectRef, Arc<FontProgramCell>>>,
    /// Number of font-file streams decoded, successfully or not.
    font_program_decodes: AtomicUsize,
}

/// A font program, decoded on first use; a failure holds the error when its
/// variant can be rebuilt, `None` when it cannot.
type FontProgramCell =
    OnceLock<std::result::Result<Arc<crate::font::FontProgramData>, Option<JustPdfError>>>;

const SHORTEST_OBJ_STREAM_PAIR: usize = b"1 2 ".len();
const PAIRS_PER_MARK_WHEN_SHORT: usize = 16;

struct ObjStmPair {
    obj_num: i64,
    offset: i64,
}

struct ObjStm {
    decoded: Vec<u8>,
    first: i64,
    pair_count: usize,
    pairs_per_mark: usize,
    marks: Vec<u32>,
    by_number: OnceLock<Vec<u32>>,
}

impl ObjStm {
    fn new(decoded: Vec<u8>, first: i64, n: u64) -> Self {
        #[cfg(test)]
        OBJ_STREAM_INDEX_PARSES.with(|c| c.set(c.get() + 1));

        let pairs_that_fit = decoded.len() / SHORTEST_OBJ_STREAM_PAIR;
        let mut positions = Vec::new();
        let mut tokenizer = Tokenizer::new(&decoded);
        while positions.len() < pairs_that_fit && (positions.len() as u64) < n {
            let Ok(at) = u32::try_from(tokenizer.pos()) else {
                break;
            };
            if next_obj_stream_pair(&mut tokenizer).is_none() {
                break;
            }
            positions.push(at);
        }
        let pair_count = positions.len();
        let two_tables = 2 * pair_count * size_of::<u32>();
        let pairs_per_mark = if two_tables <= decoded.len() {
            1
        } else {
            PAIRS_PER_MARK_WHEN_SHORT
        };
        let mut marks: Vec<u32> = positions
            .into_iter()
            .skip(pairs_per_mark)
            .step_by(pairs_per_mark)
            .collect();
        marks.shrink_to_fit();
        Self {
            decoded,
            first,
            pair_count,
            pairs_per_mark,
            marks,
            by_number: OnceLock::new(),
        }
    }

    fn pairs_from(&self, index: usize) -> impl Iterator<Item = ObjStmPair> + '_ {
        let mark = index / self.pairs_per_mark;
        let at = match mark {
            0 => 0,
            _ => self.marks.get(mark - 1).map_or(0, |&at| at as usize),
        };
        let mut tokenizer = Tokenizer::new_at(&self.decoded, at);
        std::iter::from_fn(move || next_obj_stream_pair(&mut tokenizer))
            .take(self.pair_count.saturating_sub(mark * self.pairs_per_mark))
            .skip(index % self.pairs_per_mark)
    }

    fn pair(&self, index: usize) -> Option<ObjStmPair> {
        self.pairs_from(index).next()
    }

    fn pair_naming(&self, obj_num: u32) -> Option<ObjStmPair> {
        let by_number = self.by_number.get_or_init(|| {
            let mut first_index = BTreeMap::new();
            for (index, pair) in (0u32..).zip(self.pairs_from(0)) {
                first_index.entry(pair.obj_num).or_insert(index);
            }
            let mut indices: Vec<u32> = first_index.into_values().collect();
            indices.shrink_to_fit();
            indices
        });
        let number_at = |&index: &u32| self.pair(index as usize).map(|pair| pair.obj_num);
        let found = by_number
            .binary_search_by_key(&Some(i64::from(obj_num)), number_at)
            .ok()?;
        self.pair(by_number[found] as usize)
    }

    fn position_of(&self, pair: &ObjStmPair) -> Option<usize> {
        let first = usize::try_from(self.first).ok()?;
        let offset = usize::try_from(pair.offset).ok()?;
        first
            .checked_add(offset)
            .filter(|&at| at < self.decoded.len())
    }
}

fn next_obj_stream_pair(tokenizer: &mut Tokenizer<'_>) -> Option<ObjStmPair> {
    #[cfg(test)]
    OBJ_STREAM_PAIR_READS.with(|c| c.set(c.get() + 1));

    use crate::tokenizer::token::Token;
    let Ok(Some(Token::Integer(obj_num))) = tokenizer.next_token() else {
        return None;
    };
    let Ok(Some(Token::Integer(offset))) = tokenizer.next_token() else {
        return None;
    };
    Some(ObjStmPair { obj_num, offset })
}

enum Loaded {
    TopLevel { obj: PdfObject, gen_num: u16 },
    Packed(PdfObject),
}

impl Loaded {
    fn into_object(self) -> PdfObject {
        match self {
            Self::TopLevel { obj, .. } | Self::Packed(obj) => obj,
        }
    }
}

fn without_data(held: &Option<PdfObject>) -> PdfObject {
    match held {
        Some(PdfObject::Stream { dict, .. }) => PdfObject::Stream {
            dict: dict.clone(),
            data: Vec::new(),
        },
        Some(obj) => obj.clone(),
        None => PdfObject::Null,
    }
}

fn not_found(iref: &IndirectRef) -> JustPdfError {
    JustPdfError::ObjectNotFound {
        obj_num: iref.obj_num,
        gen_num: iref.gen_num,
    }
}

fn object_stream_failure(obj_stream_num: u32, error: &JustPdfError) -> JustPdfError {
    let mut failure = error
        .rebuilt()
        .unwrap_or_else(|| JustPdfError::InvalidObject {
            offset: 0,
            detail: error.to_string(),
        });
    let stream = format!("object stream {obj_stream_num}");
    if let JustPdfError::StreamDecode { detail, .. }
    | JustPdfError::InvalidToken { detail, .. }
    | JustPdfError::InvalidObject { detail, .. }
    | JustPdfError::EncryptionError { detail } = &mut failure
        && detail
            .strip_prefix(&stream)
            .is_none_or(|rest| rest.starts_with(|c: char| c.is_ascii_digit()))
    {
        *detail = format!("{stream}: {detail}");
    }
    failure
}

struct LoadPath {
    entered: Vec<IndirectRef>,
    reached_back_to: usize,
}

impl LoadPath {
    const NOWHERE: usize = usize::MAX;
    const OUTERMOST: usize = 1;

    fn new() -> Self {
        Self {
            entered: Vec::new(),
            reached_back_to: Self::NOWHERE,
        }
    }

    fn enter(&mut self, iref: &IndirectRef) -> Result<()> {
        if let Some(i) = self.entered.iter().position(|r| r == iref) {
            self.reached_back_to = self.reached_back_to.min(i + 1);
            return Err(JustPdfError::CircularReference {
                obj_num: iref.obj_num,
                gen_num: iref.gen_num,
            });
        }
        self.entered.push(iref.clone());
        Ok(())
    }

    fn leave(&mut self, iref: &IndirectRef) {
        self.entered.retain(|r| r != iref);
    }

    fn track_dependence<T>(&mut self, load: impl FnOnce(&mut Self) -> T) -> (T, bool) {
        let requested_at = self.entered.len();
        let before = std::mem::replace(&mut self.reached_back_to, Self::NOWHERE);
        let loaded = load(self);
        let depends_on_path = self.reached_back_to < requested_at;
        self.reached_back_to = self.reached_back_to.min(before);
        (loaded, depends_on_path)
    }
}

/// Refuse an `/Encrypt` dictionary whose `/Filter` names a security
/// handler other than `Standard` (a missing `/Filter` reads as `Standard`).
fn check_security_handler(encrypt_dict: &PdfDict) -> Result<()> {
    let filter = encrypt_dict.get_name(b"Filter").unwrap_or(b"Standard");
    if filter != b"Standard" {
        return Err(JustPdfError::UnsupportedEncryption {
            detail: format!("unsupported security handler: {}", preview_bytes(filter)),
        });
    }
    Ok(())
}

#[cfg(test)]
thread_local! {
    static OBJ_STREAM_INDEX_PARSES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static OBJ_STREAM_LOADS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static OBJ_STREAM_PAIR_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static HEADER_INDEX_BUILDS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

const MAX_VISITED_FOR_FILTERS: usize = 32;

fn missing_unless_over_limit(loaded: Result<PdfObject>) -> Result<PdfObject> {
    match loaded {
        Err(e @ JustPdfError::LimitExceeded { .. }) => Err(e),
        loaded => Ok(loaded.unwrap_or(PdfObject::Null)),
    }
}

impl std::fmt::Debug for PdfDocument {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let obj_cache_len = self.objects.read().map(|c| c.len()).unwrap_or(0);
        f.debug_struct("PdfDocument")
            .field("version", &self.version)
            .field("xref", &self.xref)
            .field("data", &self.data)
            .field("objects_cached", &obj_cache_len)
            .field("security", &self.security)
            .finish()
    }
}

impl PdfDocument {
    /// Open a PDF file from a path.
    pub fn open(path: &Path) -> Result<Self> {
        let data = std::fs::read(path)?;
        Self::from_bytes(data)
    }

    /// Parse a PDF from an in-memory byte vector.
    pub fn from_bytes(data: Vec<u8>) -> Result<Self> {
        Self::from_pdf_data(PdfData::Owned(data))
    }

    /// Internal constructor shared by all entry points.
    fn from_pdf_data(data: PdfData) -> Result<Self> {
        let bytes = data.as_bytes();
        if bytes.len() < 8 {
            return Err(JustPdfError::NotPdf);
        }

        // Parse version from header: %PDF-X.Y
        let version = parse_version(bytes)?;

        // Load xref
        let xref = xref::load_xref(bytes)?;

        let mut doc = Self {
            version,
            xref,
            data,
            objects: RwLock::new(LruCache::new(DEFAULT_CACHE_CAPACITY)),
            security: None,
            decoded_obj_streams: RwLock::new(HashMap::new()),
            header_index: OnceLock::new(),
            font_programs: RwLock::new(HashMap::new()),
            font_program_decodes: AtomicUsize::new(0),
        };

        // Detect encryption
        doc.detect_encryption()?;

        Ok(doc)
    }

    /// Open a PDF file using memory-mapped I/O.
    ///
    /// This avoids copying the entire file into memory, which can be
    /// beneficial for very large documents.
    #[cfg(feature = "mmap")]
    pub fn open_mmap(path: &Path) -> Result<Self> {
        let file = std::fs::File::open(path)?;
        // SAFETY: We keep the Mmap alive for the lifetime of PdfDocument.
        // The file must not be modified while mapped.
        let mmap = unsafe { memmap2::Mmap::map(&file)? };
        Self::from_pdf_data(PdfData::Mmap(mmap))
    }

    /// Construct a `PdfDocument` from pre-built parts (used by the
    /// repair module when the normal xref/trailer is damaged).
    pub(crate) fn from_raw_parts(data: Vec<u8>, xref: Xref, version: (u8, u8)) -> Self {
        Self {
            version,
            xref,
            data: PdfData::Owned(data),
            objects: RwLock::new(LruCache::new(DEFAULT_CACHE_CAPACITY)),
            security: None,
            decoded_obj_streams: RwLock::new(HashMap::new()),
            header_index: OnceLock::new(),
            font_programs: RwLock::new(HashMap::new()),
            font_program_decodes: AtomicUsize::new(0),
        }
    }

    /// Detect and initialize encryption from the trailer.
    fn detect_encryption(&mut self) -> Result<()> {
        // Check for /Encrypt in trailer
        let encrypt_ref = match self.xref.trailer.get_ref(b"Encrypt") {
            Some(r) => r.clone(),
            None => {
                // Also check for inline /Encrypt dict
                if self.xref.trailer.get_dict(b"Encrypt").is_some() {
                    return self.detect_encryption_inline();
                }
                return Ok(());
            }
        };

        // Load the encryption dictionary object (without decryption!)
        let encrypt_obj = self
            .load_object_raw(&encrypt_ref, &mut LoadPath::new())?
            .ok_or_else(|| not_found(&encrypt_ref))?
            .into_object();
        let encrypt_dict = match &encrypt_obj {
            PdfObject::Dict(d) => d,
            _ => {
                return Err(JustPdfError::EncryptionError {
                    detail: "encryption object is not a dictionary".into(),
                });
            }
        };

        check_security_handler(encrypt_dict)?;
        let ed = crypto::EncryptionDict::from_dict(encrypt_dict)?;

        // Extract file ID from trailer
        let file_id = self.extract_file_id();

        let mut state = SecurityState::new(ed, file_id, Some(encrypt_ref.obj_num));

        // Try empty password (very common for user-password-only PDFs)
        if let Ok(key) = crypto::auth::authenticate(&state, b"") {
            state.file_key = Some(key);
            self.decoded_obj_streams
                .write()
                .unwrap()
                .retain(|_, loaded| loaded.is_ok());
        }

        self.security = Some(state);
        Ok(())
    }

    /// Handle inline /Encrypt dict (not an indirect reference).
    fn detect_encryption_inline(&mut self) -> Result<()> {
        let encrypt_dict = self.xref.trailer.get_dict(b"Encrypt").unwrap().clone();
        check_security_handler(&encrypt_dict)?;
        let ed = crypto::EncryptionDict::from_dict(&encrypt_dict)?;

        let file_id = self.extract_file_id();
        let mut state = SecurityState::new(ed, file_id, None);

        if let Ok(key) = crypto::auth::authenticate(&state, b"") {
            state.file_key = Some(key);
        }

        self.security = Some(state);
        Ok(())
    }

    /// Extract the first element of the /ID array from the trailer.
    pub(crate) fn extract_file_id(&self) -> Vec<u8> {
        if let Some(PdfObject::Array(arr)) = self.xref.trailer.get(b"ID")
            && let Some(PdfObject::String(id)) = arr.first()
        {
            return id.clone();
        }
        Vec::new()
    }

    /// Whether the document is encrypted.
    pub fn is_encrypted(&self) -> bool {
        self.security.is_some()
    }

    /// Whether the document is encrypted and authentication has succeeded.
    pub fn is_authenticated(&self) -> bool {
        match &self.security {
            Some(s) => s.is_authenticated(),
            None => true, // Not encrypted = always accessible
        }
    }

    /// Authenticate with a password. Required for encrypted documents
    /// where the empty password doesn't work.
    pub fn authenticate(&mut self, password: &[u8]) -> Result<()> {
        let state = match &mut self.security {
            Some(s) => s,
            None => return Ok(()), // Not encrypted
        };

        if state.is_authenticated() {
            return Ok(()); // Already authenticated
        }

        let key = crypto::auth::authenticate(state, password)?;
        state.file_key = Some(key);

        // Clear cached objects — they need to be re-loaded with decryption
        self.objects.write().unwrap().clear();
        self.decoded_obj_streams.write().unwrap().clear();
        self.font_programs.write().unwrap().clear();

        Ok(())
    }

    /// Get the permission flags (if encrypted).
    pub fn permissions(&self) -> Option<crypto::Permissions> {
        self.security.as_ref().map(|s| s.permissions())
    }

    /// Get the security state (for advanced use).
    pub fn security_state(&self) -> Option<&SecurityState> {
        self.security.as_ref()
    }

    /// Number of objects declared in xref.
    pub fn object_count(&self) -> usize {
        self.xref.len()
    }

    /// The /Root (catalog) reference from the trailer.
    pub fn catalog_ref(&self) -> Option<&IndirectRef> {
        self.xref.trailer.get_ref(b"Root")
    }

    /// Get the trailer dictionary.
    pub fn trailer(&self) -> &PdfDict {
        &self.xref.trailer
    }

    /// Resolve an indirect reference to the actual object.
    /// Uses internal LRU cache. Detects circular references.
    /// Automatically decrypts if the document is encrypted and authenticated.
    /// A reference to an object the xref does not define — a free entry, a
    /// number missing from the xref, or a generation other than the one its
    /// entry defines — resolves to `Null`. So does one the xref lists but the
    /// file does not hold: an object is taken from where its entry points only
    /// if it has the requested number there, and is looked for by that number
    /// otherwise. An entry whose index is past the end of its object stream is
    /// [`JustPdfError::ObjectNotFound`] when that search finds nothing.
    ///
    /// Returns a cloned `PdfObject` (owned). The interior LRU cache is
    /// protected by a `RwLock`, so this method only requires `&self` and
    /// can be called from multiple threads simultaneously.
    pub fn resolve(&self, iref: &IndirectRef) -> Result<PdfObject> {
        Ok(self.lookup(iref)?.unwrap_or(PdfObject::Null))
    }

    pub(crate) fn resolve_held(&self, iref: &IndirectRef) -> Result<PdfObject> {
        self.lookup(iref)?.ok_or_else(|| not_found(iref))
    }

    pub(crate) fn resolve_uncached(&self, iref: &IndirectRef) -> Result<PdfObject> {
        let obj = self
            .cached(iref)
            .map_or_else(|| self.read_object(iref), Ok)?;
        Ok(obj.unwrap_or(PdfObject::Null))
    }

    pub(crate) fn resolve_without_data(&self, iref: &IndirectRef) -> Result<PdfObject> {
        self.lookup_with(iref, without_data)
    }

    fn lookup(&self, iref: &IndirectRef) -> Result<Option<PdfObject>> {
        self.lookup_with(iref, Clone::clone)
    }

    fn lookup_with<T>(
        &self,
        iref: &IndirectRef,
        copy: impl Fn(&Option<PdfObject>) -> T,
    ) -> Result<T> {
        let cached = self.objects.write().unwrap().get(iref).map(&copy);
        if let Some(copied) = cached {
            return Ok(copied);
        }
        let obj = self.read_object(iref)?;
        let copied = copy(&obj);
        if self.defines(iref) {
            self.objects.write().unwrap().insert(iref.clone(), obj);
        }
        Ok(copied)
    }

    fn cached(&self, iref: &IndirectRef) -> Option<Option<PdfObject>> {
        self.objects.write().unwrap().get(iref).cloned()
    }

    fn read_object(&self, iref: &IndirectRef) -> Result<Option<PdfObject>> {
        // Check if we need authentication
        if let Some(ref sec) = self.security
            && !sec.is_authenticated()
        {
            return Err(JustPdfError::EncryptedDocument);
        }

        if !self.defines(iref) {
            return Ok(Some(PdfObject::Null));
        }

        self.load_object(iref, &mut LoadPath::new())
    }

    /// Whether the xref defines `iref`: its entry is in use and its
    /// generation is the one that entry defines
    /// ([`XrefEntry::defined_generation`]).
    fn defines(&self, iref: &IndirectRef) -> bool {
        self.xref
            .get(iref.obj_num)
            .and_then(XrefEntry::defined_generation)
            == Some(iref.gen_num)
    }

    /// Load an object, tracking the refs entered to detect cycles.
    /// Applies decryption with the object's own key if the document is
    /// encrypted; an object from an object stream comes back already
    /// decrypted with its stream.
    fn load_object(&self, iref: &IndirectRef, path: &mut LoadPath) -> Result<Option<PdfObject>> {
        let (obj, gen_num) = match self.load_object_raw(iref, path)? {
            Some(Loaded::TopLevel { obj, gen_num }) => (obj, gen_num),
            Some(Loaded::Packed(obj)) => return Ok(Some(obj)),
            None => return Ok(None),
        };

        // Apply decryption if needed
        if let Some(ref sec) = self.security
            && sec.is_authenticated()
        {
            if self.is_plain_document_metadata(iref, &obj, sec) {
                let obj = crypto::decrypt_stream_dict(obj, sec, iref.obj_num, gen_num);
                return Ok(Some(obj));
            }
            return crypto::decrypt_object(obj, sec, iref.obj_num, gen_num).map(Some);
        }

        Ok(Some(obj))
    }

    /// Whether `obj`, loaded as `iref`, is the catalog's `/Metadata` stream
    /// and `/EncryptMetadata false` leaves its data unencrypted.
    fn is_plain_document_metadata(
        &self,
        iref: &IndirectRef,
        obj: &PdfObject,
        sec: &crypto::SecurityState,
    ) -> bool {
        let PdfObject::Stream { dict, .. } = obj else {
            return false;
        };
        if !crypto::metadata_stream_left_plain(dict, sec) {
            return false;
        }
        let Some(catalog) = self.catalog_ref().cloned() else {
            return false;
        };
        match self.resolve(&catalog) {
            Ok(PdfObject::Dict(d)) => d.get_ref(b"Metadata") == Some(iref),
            _ => false,
        }
    }

    /// Load an object without its own decryption (used for the encryption
    /// dict itself). An object from an object stream comes back decrypted
    /// with its stream.
    fn load_object_raw(&self, iref: &IndirectRef, path: &mut LoadPath) -> Result<Option<Loaded>> {
        path.enter(iref)?;

        let entry = self
            .xref
            .get(iref.obj_num)
            .ok_or_else(|| not_found(iref))?
            .clone();

        match entry {
            XrefEntry::InUse { offset, .. } => {
                match self.object_with_header_at(offset as usize, iref.obj_num)? {
                    Some((obj, _)) => Ok(Some(Loaded::TopLevel {
                        obj,
                        gen_num: iref.gen_num,
                    })),
                    None => self.find_by_header(iref.obj_num),
                }
            }
            XrefEntry::Compressed {
                obj_stream_num,
                index_within,
            } => self.load_compressed_object(iref, obj_stream_num, index_within, path),
            XrefEntry::Free { .. } => Ok(Some(Loaded::Packed(PdfObject::Null))),
        }
    }

    fn data_from_origin(&self) -> &[u8] {
        self.raw_data().get(self.xref.origin..).unwrap_or_default()
    }

    fn object_with_header_at(
        &self,
        offset: usize,
        obj_num: u32,
    ) -> Result<Option<(PdfObject, u16)>> {
        let mut tokenizer = Tokenizer::new_at(self.data_from_origin(), offset);
        match object::parse_indirect_header(&mut tokenizer) {
            Ok((found, gen_num)) if found == i64::from(obj_num) => {
                let iref = IndirectRef { obj_num, gen_num };
                let obj = object::parse_indirect_body(&mut tokenizer, offset, &iref)?;
                Ok(Some((obj, gen_num)))
            }
            _ => Ok(None),
        }
    }

    fn find_by_header(&self, obj_num: u32) -> Result<Option<Loaded>> {
        let headers = self.header_index.get_or_init(|| {
            #[cfg(test)]
            HEADER_INDEX_BUILDS.with(|c| c.set(c.get() + 1));
            repair::scan_object_headers(self.data_from_origin())
        });
        let Some(&(offset, _)) = headers.get(&obj_num) else {
            return Ok(None);
        };
        let found = self.object_with_header_at(offset, obj_num)?;
        Ok(found.map(|(obj, gen_num)| Loaded::TopLevel { obj, gen_num }))
    }

    fn load_compressed_object(
        &self,
        iref: &IndirectRef,
        obj_stream_num: u32,
        index_within: u32,
        path: &mut LoadPath,
    ) -> Result<Option<Loaded>> {
        let cached = self
            .decoded_obj_streams
            .read()
            .unwrap()
            .contains_key(&obj_stream_num);
        if !cached {
            self.cache_object_stream(obj_stream_num, path)?;
        }

        let cache = self.decoded_obj_streams.read().unwrap();
        let obj_stm = cache[&obj_stream_num]
            .as_ref()
            .map_err(|failure| object_stream_failure(obj_stream_num, failure))?;

        let index = index_within as usize;
        let pair = obj_stm
            .pair(index)
            .filter(|pair| pair.obj_num == i64::from(iref.obj_num))
            .or_else(|| obj_stm.pair_naming(iref.obj_num));
        let Some(pair) = pair else {
            let past_the_pairs = index >= obj_stm.pair_count;
            drop(cache);
            return match self.find_by_header(iref.obj_num)? {
                None if past_the_pairs => Err(not_found(iref)),
                found => Ok(found),
            };
        };
        let position = obj_stm
            .position_of(&pair)
            .ok_or_else(|| JustPdfError::InvalidObject {
                offset: 0,
                detail: format!(
                    "object stream {obj_stream_num} gives object {} an offset outside its data",
                    iref.obj_num
                ),
            })?;

        let mut tokenizer = Tokenizer::new_at(&obj_stm.decoded, position);
        let obj = object::parse_object_of(&mut tokenizer, iref)?;
        Ok(Some(Loaded::Packed(obj)))
    }

    fn cache_object_stream(&self, obj_stream_num: u32, path: &mut LoadPath) -> Result<()> {
        let (loaded, depends_on_path) =
            path.track_dependence(|path| self.load_object_stream(obj_stream_num, path));
        let mut cache = self.decoded_obj_streams.write().unwrap();
        match loaded {
            Ok(obj_stm) => {
                cache.insert(obj_stream_num, Ok(obj_stm));
                Ok(())
            }
            Err(e @ JustPdfError::CircularReference { .. }) => Err(e),
            Err(e) => {
                let failure = object_stream_failure(obj_stream_num, &e);
                if !depends_on_path {
                    cache
                        .entry(obj_stream_num)
                        .or_insert_with(|| Err(object_stream_failure(obj_stream_num, &e)));
                }
                Err(failure)
            }
        }
    }

    fn load_object_stream(&self, obj_stream_num: u32, path: &mut LoadPath) -> Result<ObjStm> {
        let stream_ref = IndirectRef {
            obj_num: obj_stream_num,
            gen_num: 0,
        };
        let loaded = self.load_object_raw(&stream_ref, path)?;
        #[cfg(test)]
        OBJ_STREAM_LOADS.with(|c| c.set(c.get() + 1));
        let stream_obj = match (loaded, &self.security) {
            (Some(Loaded::TopLevel { obj, gen_num }), Some(sec)) if sec.is_authenticated() => {
                crypto::decrypt_object(obj, sec, obj_stream_num, gen_num)?
            }
            (Some(loaded), _) => loaded.into_object(),
            (None, _) => {
                return Err(JustPdfError::InvalidObject {
                    offset: 0,
                    detail: format!("object stream {obj_stream_num} is not in the file"),
                });
            }
        };

        let PdfObject::Stream { dict, data } = &stream_obj else {
            return Err(JustPdfError::InvalidObject {
                offset: 0,
                detail: format!("object stream {obj_stream_num} is not a stream"),
            });
        };
        let first = dict
            .get_i64(b"First")
            .ok_or_else(|| JustPdfError::InvalidObject {
                offset: 0,
                detail: format!("object stream {obj_stream_num} missing /First"),
            })?;
        let n = dict.get_i64(b"N").unwrap_or(0).max(0) as u64;

        let dict = stream::with_direct_filters(dict, |r| self.load_filter_object(r, path))?;
        let decoded = stream::decode_stream(data, &dict)?;
        Ok(ObjStm::new(decoded, first, n))
    }

    fn load_filter_object(&self, iref: &IndirectRef, path: &mut LoadPath) -> Result<PdfObject> {
        if !self.defines(iref) {
            return Ok(PdfObject::Null);
        }
        if path.entered.len() >= MAX_VISITED_FOR_FILTERS {
            path.reached_back_to = LoadPath::OUTERMOST;
            return Err(JustPdfError::LimitExceeded {
                obj_num: iref.obj_num,
                gen_num: iref.gen_num,
            });
        }
        let loaded = self.load_object_raw(iref, path);
        if loaded.is_ok() {
            path.leave(iref);
        }
        missing_unless_over_limit(
            loaded.map(|found| found.map_or(PdfObject::Null, Loaded::into_object)),
        )
    }

    /// Iterate over all in-use object references.
    pub fn object_refs(&self) -> impl Iterator<Item = IndirectRef> + '_ {
        self.xref.entries.iter().filter_map(|(&obj_num, entry)| {
            entry
                .defined_generation()
                .map(|gen_num| IndirectRef { obj_num, gen_num })
        })
    }

    /// The decoded font program in the font-file stream `stream_ref`
    /// (`/FontFile`, `/FontFile2`, `/FontFile3`), shared: the stream is
    /// resolved and decoded on first use, and later calls return the same
    /// entry. A failure is returned again without another attempt, except
    /// an I/O error or a circular reference.
    pub fn font_program(
        &self,
        stream_ref: &IndirectRef,
    ) -> Result<Arc<crate::font::FontProgramData>> {
        let cached = self.font_programs.read().unwrap().get(stream_ref).cloned();
        let cell = match cached {
            Some(cell) => cell,
            None => self
                .font_programs
                .write()
                .unwrap()
                .entry(stream_ref.clone())
                .or_default()
                .clone(),
        };
        let mut fresh = None;
        let stored = cell.get_or_init(|| {
            self.font_program_decodes.fetch_add(1, Ordering::Relaxed);
            match self.decode_font_program(stream_ref) {
                Ok(program) => Ok(Arc::new(program)),
                Err(e) => {
                    let kept = e.rebuilt();
                    fresh = Some(e);
                    Err(kept)
                }
            }
        });
        match stored {
            Ok(program) => Ok(program.clone()),
            Err(kept) => {
                if kept.is_none() {
                    self.font_programs.write().unwrap().remove(stream_ref);
                }
                Err(fresh
                    .or_else(|| kept.as_ref().and_then(JustPdfError::rebuilt))
                    .unwrap_or_else(|| JustPdfError::InvalidObject {
                        offset: 0,
                        detail: format!(
                            "font program {} {} R failed to load",
                            stream_ref.obj_num, stream_ref.gen_num
                        ),
                    }))
            }
        }
    }

    fn decode_font_program(
        &self,
        stream_ref: &IndirectRef,
    ) -> Result<crate::font::FontProgramData> {
        match self.resolve(stream_ref)? {
            PdfObject::Stream { dict, data } => Ok(crate::font::FontProgramData::new(
                self.decode_stream(&dict, &data)?,
            )),
            _ => Err(JustPdfError::InvalidObject {
                offset: 0,
                detail: format!(
                    "font program {} {} R is not a stream",
                    stream_ref.obj_num, stream_ref.gen_num
                ),
            }),
        }
    }

    /// Number of font-file streams [`Self::font_program`] has decoded,
    /// successfully or not.
    #[doc(hidden)]
    pub fn font_program_decodes(&self) -> usize {
        self.font_program_decodes.load(Ordering::Relaxed)
    }

    /// Decode a stream object's data. `/Filter` and `/DecodeParms`, and the
    /// elements of either's array, may be references; one that does not
    /// resolve to a value of the right type counts as missing. More than 8
    /// references in one array, or one read through too many object streams
    /// nested by their own filters, is [`JustPdfError::LimitExceeded`].
    pub fn decode_stream(&self, dict: &PdfDict, raw_data: &[u8]) -> Result<Vec<u8>> {
        stream::decode_stream(raw_data, &*self.with_direct_filters(dict)?)
    }

    pub(crate) fn with_direct_filters<'a>(&self, dict: &'a PdfDict) -> Result<Cow<'a, PdfDict>> {
        stream::with_direct_filters(dict, |r| missing_unless_over_limit(self.resolve(r)))
    }

    /// Get the raw file data, with any bytes before its `%PDF-` header.
    /// The offsets in [`Self::xref`] count from [`Xref::origin`] in it.
    pub fn raw_data(&self) -> &[u8] {
        self.data.as_bytes()
    }

    /// Set the maximum number of parsed objects to keep in the LRU cache.
    pub fn set_cache_capacity(&mut self, capacity: usize) {
        self.objects.write().unwrap().set_capacity(capacity);
    }

    /// Return the current number of cached objects.
    pub fn cached_object_count(&self) -> usize {
        self.objects.read().unwrap().len()
    }
}

/// Parse PDF version from the header line.
fn parse_version(data: &[u8]) -> Result<(u8, u8)> {
    xref::find_header(data)
        .map(|(_, version)| version)
        .ok_or(JustPdfError::NotPdf)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_version() {
        assert_eq!(parse_version(b"%PDF-1.7\n").unwrap(), (1, 7));
        assert_eq!(parse_version(b"%PDF-2.0\n").unwrap(), (2, 0));
        assert_eq!(parse_version(b"%PDF-1.4 stuff").unwrap(), (1, 4));
    }

    #[test]
    fn test_parse_version_not_pdf() {
        assert!(parse_version(b"Hello World").is_err());
        assert!(parse_version(b"").is_err());
    }

    #[test]
    fn test_parse_version_offset() {
        // Some PDFs have garbage before %PDF-
        assert_eq!(parse_version(b"\xEF\xBB\xBF%PDF-1.7\n").unwrap(), (1, 7));
    }

    /// Build a minimal valid PDF in memory for testing.
    fn build_minimal_pdf() -> Vec<u8> {
        let mut pdf = Vec::new();
        // Header
        pdf.extend_from_slice(b"%PDF-1.4\n");

        // Object 1: Catalog
        let obj1_offset = pdf.len();
        pdf.extend_from_slice(b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n");

        // Object 2: Pages
        let obj2_offset = pdf.len();
        pdf.extend_from_slice(b"2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n");

        // Object 3: Page
        let obj3_offset = pdf.len();
        pdf.extend_from_slice(
            b"3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] >>\nendobj\n",
        );

        // Xref table
        let xref_offset = pdf.len();
        pdf.extend_from_slice(b"xref\n");
        pdf.extend_from_slice(b"0 4\n");
        pdf.extend_from_slice(b"0000000000 65535 f \r\n");
        pdf.extend_from_slice(format!("{:010} 00000 n \r\n", obj1_offset).as_bytes());
        pdf.extend_from_slice(format!("{:010} 00000 n \r\n", obj2_offset).as_bytes());
        pdf.extend_from_slice(format!("{:010} 00000 n \r\n", obj3_offset).as_bytes());

        // Trailer
        pdf.extend_from_slice(b"trailer\n<< /Size 4 /Root 1 0 R >>\n");
        pdf.extend_from_slice(format!("startxref\n{xref_offset}\n%%EOF\n").as_bytes());

        pdf
    }

    /// A one-page PDF whose trailer `/Encrypt` is `encrypt` (a dictionary
    /// body): written inline in the trailer, or as object 4.
    fn build_encrypted_pdf(encrypt: &str, inline: bool) -> Vec<u8> {
        let mut pdf = b"%PDF-1.4\n".to_vec();
        let bodies = [
            "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] >>".to_string(),
            if inline {
                "null".to_string()
            } else {
                encrypt.to_string()
            },
        ];
        let mut offsets = Vec::new();
        for (i, body) in bodies.iter().enumerate() {
            offsets.push(pdf.len());
            pdf.extend_from_slice(format!("{} 0 obj\n{body}\nendobj\n", i + 1).as_bytes());
        }
        let xref = pdf.len();
        pdf.extend_from_slice(b"xref\n0 5\n0000000000 65535 f \n");
        for offset in offsets {
            pdf.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
        }
        pdf.extend_from_slice(
            format!(
                "trailer\n<< /Size 5 /Root 1 0 R /Encrypt {} /ID [<00112233445566778899aabbccddeeff> <00112233445566778899aabbccddeeff>] >>\nstartxref\n{xref}\n%%EOF\n",
                if inline { encrypt } else { "4 0 R" }
            )
            .as_bytes(),
        );
        pdf
    }

    #[test]
    fn opening_a_file_with_an_invalid_key_length_is_an_encryption_error() {
        let zeros = "0".repeat(64);
        for length in [0, -8, 256, 44] {
            let encrypt = format!(
                "<< /Filter /Standard /V 2 /R 3 /Length {length} /O <{zeros}> /U <{zeros}> /P -4 >>"
            );
            for inline in [false, true] {
                let result = PdfDocument::from_bytes(build_encrypted_pdf(&encrypt, inline));
                assert!(
                    matches!(result, Err(JustPdfError::EncryptionError { .. })),
                    "/Length {length}, inline {inline}: {:?}",
                    result.err()
                );
            }
        }
        // Another security handler is unsupported, whatever its /Length.
        let other =
            format!("<< /Filter /Other /V 2 /R 3 /Length 0 /O <{zeros}> /U <{zeros}> /P -4 >>");
        for inline in [false, true] {
            let result = PdfDocument::from_bytes(build_encrypted_pdf(&other, inline));
            assert!(
                matches!(result, Err(JustPdfError::UnsupportedEncryption { .. })),
                "inline {inline}: {:?}",
                result.err()
            );
        }
        let named = format!(
            "<< /Filter /X#1b#5b31m{} /V 2 /R 3 /O <{zeros}> /U <{zeros}> /P -4 >>",
            "A".repeat(10_000)
        );
        let error = PdfDocument::from_bytes(build_encrypted_pdf(&named, false))
            .unwrap_err()
            .to_string();
        assert!(error.len() < 200, "{} bytes", error.len());
        assert!(!error.contains(char::is_control), "{error:?}");
        // A /V that asks for a longer key than its /R's MD5-based derivation
        // can give opens without a panic.
        let v5_r3 = format!("<< /Filter /Standard /V 5 /R 3 /O <{zeros}> /U <{zeros}> /P -4 >>");
        assert!(PdfDocument::from_bytes(build_encrypted_pdf(&v5_r3, false)).is_ok());
        let valid = format!(
            "<< /Filter /Standard /V 2 /R 3 /Length 128 /O <{zeros}> /U <{zeros}> /P -4 >>"
        );
        for inline in [false, true] {
            let doc = PdfDocument::from_bytes(build_encrypted_pdf(&valid, inline)).unwrap();
            assert!(doc.is_encrypted(), "inline {inline}");
        }
    }

    /// Build a tiny PDF that uses an xref stream and an ObjStm. The ObjStm's
    /// data section is preceded by a single byte of whitespace padding, so
    /// `/First` is one byte greater than the position the tokenizer reaches
    /// after consuming the index pairs. Object 1 (Catalog) is placed at
    /// `index_within = 1` of the ObjStm so the off-by-one would route the
    /// parser into the previous object's bytes.
    fn build_objstm_pdf_with_first_padding() -> Vec<u8> {
        build_objstm_pdf("2", None, None)
    }

    /// The ObjStm PDF of [`build_objstm_pdf_with_first_padding`] with the
    /// ObjStm's `/N` value, index text and `/First` value given as the literal
    /// text written to the file. `None` keeps the well-formed index
    /// `"2 0 1 <len(obj2)> "` and a `/First` equal to its length.
    fn build_objstm_pdf(n: &str, index_text: Option<&str>, first: Option<&str>) -> Vec<u8> {
        // ObjStm payload: pair[0] = (2, 0), pair[1] = (1, len(obj2_data)).
        let obj2_data = "<< /Type /Pages /Kids [3 0 R] /Count 1 >>";
        let obj1_data = "<< /Type /Catalog /Pages 2 0 R >>";

        // In the default index, the trailing space after the last integer is
        // the padding that makes /First one byte beyond where the tokenizer
        // naturally stops.
        let index_text = match index_text {
            Some(text) => text.to_string(),
            None => format!("2 0 1 {} ", obj2_data.len()),
        };
        let first = match first {
            Some(text) => text.to_string(),
            None => index_text.len().to_string(),
        };
        build_pdf_with_container(&stream_body(
            &format!("/Type /ObjStm /N {n} /First {first}"),
            format!("{index_text}{obj2_data}{obj1_data}").as_bytes(),
        ))
    }

    fn stream_body(entries: &str, data: &[u8]) -> Vec<u8> {
        let mut body = format!("<< {entries} /Length {} >>\nstream\n", data.len()).into_bytes();
        body.extend_from_slice(data);
        body.extend_from_slice(b"\nendstream");
        body
    }

    fn build_pdf_with_container(object_4: &[u8]) -> Vec<u8> {
        let page = b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] >>";
        build_packed_pdf(&[(3, page), (4, object_4)], &[(1, 4, 1), (2, 4, 0)])
    }

    fn build_packed_pdf(plain: &[(u8, &[u8])], packed: &[(u8, u8, u8)]) -> Vec<u8> {
        build_packed_pdf_with("", plain, packed)
    }

    fn build_packed_pdf_with(
        trailer: &str,
        plain: &[(u8, &[u8])],
        packed: &[(u8, u8, u8)],
    ) -> Vec<u8> {
        let numbers = plain.iter().map(|o| o.0).chain(packed.iter().map(|o| o.0));
        let xref_num = numbers.max().unwrap() + 1;
        let mut entries = vec![[0u8; 4]; usize::from(xref_num) + 1];
        let in_use = |offset: usize| {
            let [high, low] = u16::try_from(offset).unwrap().to_be_bytes();
            [1, high, low, 0]
        };
        let mut pdf = b"%PDF-1.5\n%\xE2\xE3\xCF\xD3\n".to_vec();
        for (num, body) in plain {
            entries[usize::from(*num)] = in_use(pdf.len());
            pdf.extend_from_slice(format!("{num} 0 obj\n").as_bytes());
            pdf.extend_from_slice(body);
            pdf.extend_from_slice(b"\nendobj\n");
        }
        for (num, container, index) in packed {
            entries[usize::from(*num)] = [2, 0, *container, *index];
        }
        let xref = pdf.len();
        entries[usize::from(xref_num)] = in_use(xref);
        let size = xref_num + 1;
        pdf.extend_from_slice(format!("{xref_num} 0 obj\n").as_bytes());
        pdf.extend_from_slice(&stream_body(
            &format!("/Type /XRef /W [1 2 1] /Size {size} /Root 1 0 R {trailer}"),
            &entries.concat(),
        ));
        pdf.extend_from_slice(format!("\nendobj\nstartxref\n{xref}\n%%EOF\n").as_bytes());
        pdf
    }

    /// Regression: an object stream whose `/First` exceeds the byte position
    /// reached by tokenizing the index pairs (because of trailing whitespace
    /// padding) must still resolve every contained object correctly. Before
    /// the fix, `load_compressed_object` inferred `first = tokenizer.pos()`,
    /// which was off by the length of that whitespace, so every compressed
    /// object's `abs_offset` landed one byte too early — typically on the
    /// closing `>` of the previous object — and parsing failed.
    #[test]
    fn test_objstm_first_padding_regression() {
        let data = build_objstm_pdf_with_first_padding();
        let doc = PdfDocument::from_bytes(data).unwrap();

        // Object 2 (Pages) lives at index_within = 0 — even with the bug
        // this would parse, since first + 0 still hits whitespace and the
        // tokenizer skips it. Verify it still works after the fix.
        let pages = doc
            .resolve(&IndirectRef {
                obj_num: 2,
                gen_num: 0,
            })
            .unwrap();
        match &pages {
            PdfObject::Dict(d) => {
                assert_eq!(d.get_name(b"Type"), Some(b"Pages".as_slice()));
            }
            other => panic!("expected /Pages dict, got {other:?}"),
        }

        // Object 1 (Catalog) lives at index_within = 1 — the off-by-one
        // bug would steer the parser into the tail of obj 2's `>>` and
        // produce an "unexpected '>'" error (or the wrong dict).
        let catalog = doc
            .resolve(&IndirectRef {
                obj_num: 1,
                gen_num: 0,
            })
            .unwrap();
        match &catalog {
            PdfObject::Dict(d) => {
                assert_eq!(
                    d.get_name(b"Type"),
                    Some(b"Catalog".as_slice()),
                    "expected /Catalog at idx 1; getting /Pages would mean off-by-one"
                );
            }
            other => panic!("expected /Catalog dict, got {other:?}"),
        }
    }

    fn resolve_plain(doc: &PdfDocument, obj_num: u32) -> Result<PdfObject> {
        doc.resolve(&IndirectRef {
            obj_num,
            gen_num: 0,
        })
    }

    /// `/Type` of object `obj_num` (generation 0) in `doc`.
    fn resolved_type(doc: &PdfDocument, obj_num: u32) -> Result<Option<Vec<u8>>> {
        let obj = resolve_plain(doc, obj_num)?;
        Ok(obj
            .as_dict()
            .and_then(|d| d.get_name(b"Type"))
            .map(<[u8]>::to_vec))
    }

    #[test]
    fn test_objstm_huge_n_resolves_the_pairs_present() {
        let data = build_objstm_pdf("1099511627776", None, None);
        let doc = PdfDocument::from_bytes(data).unwrap();

        assert_eq!(
            resolved_type(&doc, 2).unwrap().as_deref(),
            Some(b"Pages".as_slice())
        );
        assert_eq!(
            resolved_type(&doc, 1).unwrap().as_deref(),
            Some(b"Catalog".as_slice())
        );
    }

    #[test]
    fn test_objstm_offsets_are_parsed_once_per_stream() {
        OBJ_STREAM_INDEX_PARSES.with(|c| c.set(0));
        let doc = PdfDocument::from_bytes(build_objstm_pdf_with_first_padding()).unwrap();

        assert_eq!(
            resolved_type(&doc, 2).unwrap().as_deref(),
            Some(b"Pages".as_slice())
        );
        assert_eq!(
            resolved_type(&doc, 1).unwrap().as_deref(),
            Some(b"Catalog".as_slice())
        );
        assert_eq!(OBJ_STREAM_INDEX_PARSES.with(|c| c.get()), 1);
    }

    #[test]
    fn test_the_index_of_an_object_stream_takes_no_more_memory_than_the_decoded_data() {
        let numbered = |from: usize, n: usize| {
            let index: String = (from..from + n).map(|num| format!("{num} 2 ")).collect();
            (index, from, 1, n)
        };
        let mut cases = vec![
            ("1 2 ".repeat(70_000), 1, 0, 70_000),
            ("1 2 1 2".into(), 1, 0, 1),
            numbered(10_000, 100),
            numbered(0, 70_000),
        ];
        cases.extend((1..100).map(|n| numbered(0, n)));
        for (decoded, from, step, pairs) in cases {
            let obj_stm = ObjStm::new(decoded.into_bytes(), 0, u64::MAX);
            assert_eq!(obj_stm.pair_count, pairs);
            for index in [0, pairs / 2, pairs - 1] {
                let pair = obj_stm.pair(index).unwrap();
                assert_eq!(obj_stm.position_of(&pair), Some(2));
                assert_eq!(pair.obj_num, (from + step * index) as i64);
                let named = obj_stm.pair_naming(pair.obj_num as u32).unwrap();
                assert_eq!(named.obj_num, pair.obj_num);
            }
            assert!(obj_stm.pair(pairs).is_none());

            let kept = obj_stm.marks.capacity() + obj_stm.by_number.get().unwrap().capacity();
            assert!(kept * size_of::<u32>() <= obj_stm.decoded.len(), "{pairs}");
        }
    }

    #[test]
    fn test_a_pair_is_read_without_those_before_it_where_the_data_has_room() {
        let index: String = (10_000..10_100).map(|num| format!("{num} 2 ")).collect();
        let obj_stm = ObjStm::new(index.into_bytes(), 0, u64::MAX);
        let reads = counted(&OBJ_STREAM_PAIR_READS, || {
            assert_eq!(obj_stm.pair(47).unwrap().obj_num, 10_047);
        });
        assert_eq!(reads, 1);
    }

    #[test]
    fn test_objstm_index_that_fails_to_tokenize_keeps_the_pairs_before_it() {
        OBJ_STREAM_INDEX_PARSES.with(|c| c.set(0));
        let doc = PdfDocument::from_bytes(build_objstm_pdf("3", Some("2 0 1 41 > "), Some("11")))
            .unwrap();

        assert_eq!(
            resolved_type(&doc, 2).unwrap().as_deref(),
            Some(b"Pages".as_slice())
        );
        assert_eq!(
            resolved_type(&doc, 1).unwrap().as_deref(),
            Some(b"Catalog".as_slice())
        );
        assert_eq!(OBJ_STREAM_INDEX_PARSES.with(|c| c.get()), 1);
    }

    #[test]
    fn test_objstm_n_above_the_pairs_present_resolves_them() {
        let doc = PdfDocument::from_bytes(build_objstm_pdf("5", None, None)).unwrap();

        assert_eq!(
            resolved_type(&doc, 2).unwrap().as_deref(),
            Some(b"Pages".as_slice())
        );
        assert_eq!(
            resolved_type(&doc, 1).unwrap().as_deref(),
            Some(b"Catalog".as_slice())
        );
    }

    #[test]
    fn test_objstm_n_below_the_pairs_present_leaves_later_indices_unfound() {
        let doc = PdfDocument::from_bytes(build_objstm_pdf("1", None, None)).unwrap();

        assert_eq!(
            resolved_type(&doc, 2).unwrap().as_deref(),
            Some(b"Pages".as_slice())
        );
        assert!(matches!(
            resolved_type(&doc, 1),
            Err(JustPdfError::ObjectNotFound { .. })
        ));
    }

    #[test]
    fn an_object_nests_64_levels() {
        let arrays = |n: usize| format!("{}{}", "[".repeat(n), "]".repeat(n));
        let dicts = |n: usize| format!("{}null{}", "<</A ".repeat(n), ">>".repeat(n));
        let both = |n: usize| {
            let pairs = format!("{}{}", "[<</A ".repeat(n / 2), arrays(n % 2));
            format!(
                "{pairs}{}{}",
                if n.is_multiple_of(2) { "null" } else { "" },
                ">>]".repeat(n / 2)
            )
        };
        let shapes: [&dyn Fn(usize) -> String; 3] = [&arrays, &dicts, &both];
        for nested in shapes {
            let open = |n: usize| {
                let packed = stream_body(
                    "/Type /ObjStm /N 1 /First 4",
                    format!("1 0 {}", nested(n)).as_bytes(),
                );
                PdfDocument::from_bytes(build_packed_pdf(
                    &[(3, nested(n).as_bytes()), (4, &packed)],
                    &[(1, 4, 0)],
                ))
                .unwrap()
            };
            for obj_num in [3, 1] {
                assert!(resolve_plain(&open(64), obj_num).is_ok(), "{}", nested(64));
                match resolve_plain(&open(65), obj_num) {
                    Err(JustPdfError::LimitExceeded { obj_num: named, .. }) => {
                        assert_eq!(named, obj_num);
                    }
                    other => panic!("object {obj_num} as {}: {other:?}", nested(65)),
                }
            }
        }
    }

    #[test]
    fn a_stream_s_dictionary_is_a_level() {
        let nested = |n: usize| {
            stream_body(
                &format!("/A {}{}", "[".repeat(n - 1), "]".repeat(n - 1)),
                b"data",
            )
        };
        let open =
            |n: usize| PdfDocument::from_bytes(build_packed_pdf(&[(3, &nested(n))], &[])).unwrap();
        assert!(resolve_plain(&open(64), 3).is_ok());
        assert!(matches!(
            resolve_plain(&open(65), 3),
            Err(JustPdfError::LimitExceeded { obj_num: 3, .. })
        ));
    }

    #[test]
    fn a_packed_object_of_200_000_nested_arrays_is_an_error() {
        let data = crate::writer::encode_flate(&[b"1 0 ".to_vec(), vec![b'['; 200_000]].concat());
        let container = stream_body(
            "/Type /ObjStm /N 1 /First 4 /Filter /FlateDecode",
            &data.unwrap(),
        );
        let doc =
            PdfDocument::from_bytes(build_packed_pdf(&[(4, &container)], &[(1, 4, 0)])).unwrap();
        assert!(matches!(
            resolve_plain(&doc, 1),
            Err(JustPdfError::LimitExceeded { obj_num: 1, .. })
        ));
    }

    #[test]
    fn an_object_nested_to_the_limit_is_saved_reopened_and_journalled() {
        let dict = format!("{}null{}", "[<</A ".repeat(32), ">>]".repeat(32));
        let stream = stream_body(&format!("/A {}{}", "[".repeat(63), "]".repeat(63)), b"data");
        let source = build_packed_pdf(&[(3, dict.as_bytes()), (4, &stream)], &[]);
        let source = PdfDocument::from_bytes(source).unwrap();
        let opened = PdfDocument::from_bytes(build_minimal_pdf()).unwrap();
        for obj_num in [3, 4] {
            let object = resolve_plain(&source, obj_num).unwrap();
            let mut modifier = crate::writer::DocumentModifier::from_document(&opened).unwrap();
            let added = modifier.add_object(object.clone());
            let saved = PdfDocument::from_bytes(modifier.build().unwrap()).unwrap();
            assert_eq!(saved.resolve(&added).unwrap(), object);

            let mut journal = crate::journal::Journal::new();
            journal.record(crate::journal::Operation::ModifyObject {
                obj_num,
                old_value: object.clone(),
            });
            let read = crate::journal::Journal::from_bytes(&journal.to_bytes())
                .unwrap()
                .undo();
            assert!(matches!(
                read,
                Some(crate::journal::Operation::ModifyObject { old_value, .. }) if old_value == object
            ));
        }
    }

    fn counted(
        counter: &'static std::thread::LocalKey<std::cell::Cell<usize>>,
        run: impl FnOnce(),
    ) -> usize {
        let before = counter.get();
        run();
        counter.get() - before
    }

    fn obj_stream_loads(run: impl FnOnce()) -> usize {
        counted(&OBJ_STREAM_LOADS, run)
    }

    #[test]
    fn test_an_object_stream_that_fails_is_loaded_once() {
        let objstm = "/Type /ObjStm /N 2 /First 8";
        let stream = |entries: &str| stream_body(entries, b"not Flate data");
        let decode_error: fn(&JustPdfError) -> bool =
            |e| matches!(e, JustPdfError::StreamDecode { .. });
        let invalid_object: fn(&JustPdfError) -> bool =
            |e| matches!(e, JustPdfError::InvalidObject { .. });
        for (what, container, is_expected) in [
            (
                "corrupt data",
                stream(&format!("{objstm} /Filter /FlateDecode")),
                decode_error,
            ),
            (
                "corrupt data, a filter that is its own object",
                stream(&format!("{objstm} /Filter [2 0 R /FlateDecode]")),
                decode_error,
            ),
            ("no /First", stream("/Type /ObjStm /N 2"), invalid_object),
            (
                "not a stream",
                b"<< /Type /ObjStm >>".to_vec(),
                invalid_object,
            ),
        ] {
            let doc = PdfDocument::from_bytes(build_pdf_with_container(&container)).unwrap();
            let loads = obj_stream_loads(|| {
                let first = resolve_plain(&doc, 2).unwrap_err();
                assert!(is_expected(&first), "{what}: {first}");
                assert_eq!(
                    first.to_string().matches("object stream 4").count(),
                    1,
                    "{what}: {first}"
                );
                for obj_num in [1, 2] {
                    let later = resolve_plain(&doc, obj_num).unwrap_err();
                    assert!(is_expected(&later), "{what}: {later}");
                    assert_eq!(later.to_string(), first.to_string(), "{what}");
                }
            });
            assert_eq!(loads, 1, "{what}");
        }
    }

    #[test]
    fn test_an_object_stream_is_named_when_the_stream_it_is_in_has_a_longer_number() {
        let container = stream_body("/Type /ObjStm /N 1", b"0 0 1");
        let doc = PdfDocument::from_bytes(build_packed_pdf(
            &[(42, &container)],
            &[(1, 4, 0), (4, 42, 0)],
        ))
        .unwrap();
        for _ in 0..2 {
            let error = resolve_plain(&doc, 1).unwrap_err().to_string();
            assert!(
                error.contains("object stream 4: object stream 42 missing /First"),
                "{error}"
            );
        }
    }

    #[test]
    fn test_an_object_stream_with_too_many_filter_references_is_loaded_once() {
        let filters = "3 0 R ".repeat(9);
        let container = stream_body(
            &format!("/Type /ObjStm /N 2 /First 8 /Filter [{filters}]"),
            b"0 0 0 2 1 2 ",
        );
        let doc = PdfDocument::from_bytes(build_pdf_with_container(&container)).unwrap();
        let loads = obj_stream_loads(|| {
            for obj_num in [2, 1] {
                let error = resolve_plain(&doc, obj_num).unwrap_err();
                assert!(
                    matches!(error, JustPdfError::LimitExceeded { .. }),
                    "{error}"
                );
            }
        });
        assert_eq!(loads, 1);
    }

    #[test]
    fn test_an_object_stream_that_hits_the_nesting_limit_is_loaded_once() {
        let nested = |i: u8, entries: &str, data: &str| {
            let filter = match i {
                16 => String::new(),
                _ => format!("/Filter {} 0 R", 12 + 2 * i),
            };
            (
                11 + 2 * i,
                stream_body(
                    &format!("/Type /ObjStm {entries} {filter}"),
                    data.as_bytes(),
                ),
            )
        };
        let mut plain = vec![nested(0, "/N 2 /First 9", "10 0 1 0 /Crypt")];
        plain.extend(
            (1..17).map(|i| nested(i, "/N 1 /First 5", &format!("{} 0 /Crypt", 10 + 2 * i))),
        );
        let plain: Vec<(u8, &[u8])> = plain.iter().map(|(n, b)| (*n, b.as_slice())).collect();
        let mut packed: Vec<(u8, u8, u8)> = (0..17).map(|i| (10 + 2 * i, 11 + 2 * i, 0)).collect();
        packed.push((1, 11, 1));
        let doc = PdfDocument::from_bytes(build_packed_pdf(&plain, &packed)).unwrap();

        for (obj_num, expected_loads) in [(10, 16), (1, 0), (10, 0)] {
            let loads = obj_stream_loads(|| {
                let error = resolve_plain(&doc, obj_num).unwrap_err();
                assert!(
                    matches!(error, JustPdfError::LimitExceeded { .. }),
                    "object {obj_num}: {error}"
                );
            });
            assert_eq!(loads, expected_loads, "object {obj_num}");
        }
    }

    #[test]
    fn test_an_object_stream_failure_that_depends_on_the_path_is_not_recorded() {
        let hex: String = crate::writer::encode_flate(b"3 0 /Crypt")
            .unwrap()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        let outer = stream_body(
            "/Type /ObjStm /N 2 /First 8 /Filter 3 0 R",
            b"1 0 2 3 42 /ASCIIHexDecode",
        );
        let inner = stream_body(
            "/Type /ObjStm /N 1 /First 4 /Filter [2 0 R 7 0 R /FlateDecode]",
            format!("{hex}>").as_bytes(),
        );
        let corrupt = stream_body(
            "/Type /ObjStm /N 1 /First 4 /Filter /FlateDecode",
            b"not Flate data",
        );
        let doc = PdfDocument::from_bytes(build_packed_pdf(
            &[(4, &outer), (5, &inner), (6, &corrupt)],
            &[(1, 4, 0), (2, 4, 1), (3, 5, 0), (7, 6, 0)],
        ))
        .unwrap();

        let loads = obj_stream_loads(|| {
            assert_eq!(resolve_plain(&doc, 1).unwrap(), PdfObject::Integer(42));
        });
        assert_eq!(loads, 3, "the outer stream, the inner and the corrupt one");
        let loads = obj_stream_loads(|| assert!(resolve_plain(&doc, 7).is_err()));
        assert_eq!(loads, 0, "the corrupt stream fails on any path");
        let loads = obj_stream_loads(|| {
            assert_eq!(
                resolve_plain(&doc, 3).unwrap(),
                PdfObject::Name(b"Crypt".to_vec())
            );
        });
        assert_eq!(loads, 1, "the inner stream failed only inside the outer");
    }

    #[test]
    fn test_a_circular_object_stream_is_not_recorded() {
        let page = b"<< /Type /Page >>";
        let doc = PdfDocument::from_bytes(build_packed_pdf(&[(3, page)], &[(1, 4, 0), (4, 4, 0)]))
            .unwrap();
        for _ in 0..2 {
            let error = resolve_plain(&doc, 1).unwrap_err();
            assert!(
                matches!(error, JustPdfError::CircularReference { obj_num: 4, .. }),
                "{error}"
            );
        }
        assert!(doc.decoded_obj_streams.read().unwrap().is_empty());
    }

    fn rc4_with_the_empty_password() -> (SecurityState, Vec<u8>) {
        let config = crypto::EncryptionConfig {
            user_password: Vec::new(),
            owner_password: b"owner".to_vec(),
            permissions: crypto::Permissions::allow_all(),
            method: crypto::EncryptionMethod::RC4_128,
            encrypt_metadata: true,
        };
        let (state, encrypt, _) = config.build(b"0123456789abcdef").unwrap();
        let mut encrypt_text = Vec::new();
        crate::writer::serialize::serialize_object(&mut encrypt_text, &PdfObject::Dict(encrypt))
            .unwrap();
        (state, encrypt_text)
    }

    fn encrypted_stream_data(state: &SecurityState, obj_num: u32, data: Vec<u8>) -> Vec<u8> {
        let dict = PdfDict::new();
        let stream = PdfObject::Stream { dict, data };
        match crypto::encrypt_object(&stream, state, obj_num, 0).unwrap() {
            PdfObject::Stream { data, .. } => data,
            _ => panic!("a stream encrypts to a stream"),
        }
    }

    #[test]
    fn test_the_empty_password_clears_a_failure_recorded_while_opening() {
        let (state, encrypt_text) = rc4_with_the_empty_password();
        let mut with_encrypt = b"8 0 6 3 77 ".to_vec();
        with_encrypt.extend_from_slice(&encrypt_text);
        let plain = stream_body(
            "/Type /ObjStm /N 2 /First 8 /DecodeParms 7 0 R",
            &with_encrypt,
        );
        let flate = crate::writer::encode_flate(b"7 0 42").unwrap();
        let data = encrypted_stream_data(&state, 4, flate);
        let encrypted = stream_body("/Type /ObjStm /N 1 /First 4 /Filter /FlateDecode", &data);
        let doc = PdfDocument::from_bytes(build_packed_pdf_with(
            "/Encrypt 6 0 R /ID [(0123456789abcdef) (0123456789abcdef)]",
            &[(3, &plain), (4, &encrypted)],
            &[(8, 3, 0), (6, 3, 1), (7, 4, 0)],
        ))
        .unwrap();

        assert!(doc.is_encrypted() && doc.is_authenticated());
        assert_eq!(resolve_plain(&doc, 7).unwrap(), PdfObject::Integer(42));
        assert_eq!(resolve_plain(&doc, 8).unwrap(), PdfObject::Integer(77));
    }

    #[test]
    fn test_authenticate_clears_a_recorded_object_stream_failure() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/objstm_string_r4.pdf"
        );
        let mut doc = PdfDocument::open(Path::new(path)).unwrap();
        let info = doc.trailer().get_ref(b"Info").cloned().unwrap();
        let load = |doc: &PdfDocument| doc.load_object_raw(&info, &mut LoadPath::new());

        let loads = obj_stream_loads(|| {
            assert!(load(&doc).is_err());
            assert!(load(&doc).is_err());
        });
        assert_eq!(loads, 1);

        doc.authenticate(b"user").unwrap();
        assert_eq!(
            doc.resolve(&info).unwrap().as_dict().unwrap().get(b"Title"),
            Some(&PdfObject::String(b"hello-title".to_vec()))
        );
    }

    #[test]
    fn test_objstm_negative_offset_is_an_error() {
        let doc =
            PdfDocument::from_bytes(build_objstm_pdf("2", Some("2 0 1 -1 "), Some("9"))).unwrap();

        assert_eq!(
            resolved_type(&doc, 2).unwrap().as_deref(),
            Some(b"Pages".as_slice())
        );
        assert!(matches!(
            resolved_type(&doc, 1),
            Err(JustPdfError::InvalidObject { .. })
        ));
    }

    #[test]
    fn test_objstm_offset_past_the_data_is_an_error() {
        let doc = PdfDocument::from_bytes(build_objstm_pdf("2", Some("2 0 1 5000 "), Some("11")))
            .unwrap();

        assert_eq!(
            resolved_type(&doc, 2).unwrap().as_deref(),
            Some(b"Pages".as_slice())
        );
        assert!(matches!(
            resolved_type(&doc, 1),
            Err(JustPdfError::InvalidObject { .. })
        ));
    }

    #[test]
    fn test_objstm_negative_first_is_an_error() {
        let doc = PdfDocument::from_bytes(build_objstm_pdf("2", None, Some("-1"))).unwrap();

        assert!(matches!(
            resolved_type(&doc, 2),
            Err(JustPdfError::InvalidObject { .. })
        ));
        assert!(matches!(
            resolved_type(&doc, 1),
            Err(JustPdfError::InvalidObject { .. })
        ));
    }

    fn build_pdf_with_xref_at(objects: &[(&str, &str)], entries: &[&str]) -> Vec<u8> {
        build_pdf_counted_from_byte_0(b"", objects, entries)
    }

    fn build_pdf_counted_from_byte_0(
        leading: &[u8],
        objects: &[(&str, &str)],
        entries: &[&str],
    ) -> Vec<u8> {
        let mut pdf = [leading, b"%PDF-1.4\n"].concat();
        for (header, body) in objects {
            pdf.extend_from_slice(format!("{header} obj\n{body}\nendobj\n").as_bytes());
        }
        let xref = pdf.len();
        let size = entries.len() + 1;
        let mut table = format!("xref\n0 {size}\n0000000000 65535 f \n");
        for text in entries {
            let offset = pdf
                .windows(text.len())
                .position(|w| w == text.as_bytes())
                .unwrap_or(9_999_999);
            table += &format!("{offset:010} 00000 n \n");
        }
        pdf.extend_from_slice(table.as_bytes());
        pdf.extend_from_slice(
            format!("trailer\n<< /Size {size} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n")
                .as_bytes(),
        );
        pdf
    }

    const CATALOG: (&str, &str) = ("1 0", "<< /Type /Catalog /Pages 2 0 R >>");
    const PAGES: (&str, &str) = ("2 0", "<< /Type /Pages /Kids [3 0 R] /Count 1 >>");
    const PAGE: (&str, &str) = ("3 0", "<< /Type /Page /Parent 2 0 R >>");

    fn header_index_builds(run: impl FnOnce()) -> usize {
        counted(&HEADER_INDEX_BUILDS, run)
    }

    fn assert_not_in_the_file(doc: &PdfDocument, obj_num: u32) {
        assert_eq!(resolve_plain(doc, obj_num).unwrap(), PdfObject::Null);
        let iref = IndirectRef {
            obj_num,
            gen_num: 0,
        };
        let error = doc.resolve_held(&iref).unwrap_err();
        assert!(
            matches!(error, JustPdfError::ObjectNotFound { obj_num: n, .. } if n == obj_num),
            "{error}"
        );
    }

    fn saved_and_signed(data: &[u8]) -> [Vec<u8>; 2] {
        use crate::sign::{SigningOptions, sign_pdf};
        use crate::writer::modify::{DocumentModifier, incremental_save};

        let doc = PdfDocument::from_bytes(data.to_vec()).unwrap();
        let mut modifier = DocumentModifier::from_document(&doc).unwrap();
        modifier.set_info(b"Title", "saved");
        let saved = incremental_save(&doc, modifier).unwrap();
        let key = include_bytes!("../tests/fixtures/sign_test_key.der");
        let cert = include_bytes!("../tests/fixtures/sign_test_cert.der");
        let options = SigningOptions {
            visible: true,
            ..Default::default()
        };
        let signed = sign_pdf(&saved, key, &[cert], &options).unwrap();
        [saved, signed]
    }

    #[test]
    fn the_entries_of_a_file_with_leading_bytes_and_of_its_updates_need_no_header_search() {
        let objects = [CATALOG, PAGES, PAGE];
        let entries = ["1 0 obj", "2 0 obj", "3 0 obj"];
        for length in [0, 1, 100, 1000] {
            let leading = vec![b' '; length];
            let from_header =
                [leading.clone(), build_pdf_with_xref_at(&objects, &entries)].concat();
            let from_byte_0 = build_pdf_counted_from_byte_0(&leading, &objects, &entries);
            for (data, origin) in [(from_header, length), (from_byte_0, 0)] {
                let [saved, signed] = saved_and_signed(&data);
                for (step, file) in [("opened", data), ("saved", saved), ("signed", signed)] {
                    let builds = header_index_builds(|| {
                        let doc = PdfDocument::from_bytes(file).unwrap();
                        assert_eq!(doc.xref.origin, origin, "{length}, {step}");
                        for iref in doc.object_refs() {
                            doc.resolve_held(&iref).unwrap();
                        }
                    });
                    assert_eq!(builds, 0, "{length} bytes, origin {origin}, {step}");
                }
            }
        }
    }

    #[test]
    fn test_an_object_whose_xref_offset_is_wrong_is_found_by_its_header() {
        for (header, entry) in [
            ("4 0", "3 0 obj"),
            ("4 0", "/Kids"),
            ("4 0", "past the end of the file"),
            ("4 7", "3 0 obj"),
            ("4 7", "4 7 obj"),
        ] {
            let objects = [CATALOG, PAGES, PAGE, (header, "(this is object four)")];
            let data = build_pdf_with_xref_at(&objects, &["1 0 obj", "2 0 obj", "3 0 obj", entry]);
            let doc = PdfDocument::from_bytes(data).unwrap();
            assert_eq!(
                resolve_plain(&doc, 4).unwrap(),
                PdfObject::String(b"this is object four".to_vec()),
                "header {header}, entry at {entry}"
            );
        }
    }

    #[test]
    fn an_object_is_found_by_its_header_in_a_file_with_leading_bytes() {
        let objects = [CATALOG, PAGES, PAGE, ("4 0", "(this is object four)")];
        let entries = ["1 0 obj", "2 0 obj", "3 0 obj", "/Kids"];
        let leading = b"some bytes\n";
        let from_header = [leading.to_vec(), build_pdf_with_xref_at(&objects, &entries)].concat();
        let from_byte_0 = build_pdf_counted_from_byte_0(leading, &objects, &entries);
        for (data, origin) in [(from_header, leading.len()), (from_byte_0, 0)] {
            let doc = PdfDocument::from_bytes(data).unwrap();
            assert_eq!(doc.xref.origin, origin);
            assert_eq!(
                resolve_plain(&doc, 4).unwrap(),
                PdfObject::String(b"this is object four".to_vec()),
                "origin {origin}"
            );
        }
    }

    #[test]
    fn test_a_header_is_found_whatever_delimiter_follows_it() {
        for object in [
            "4 0 obj(four)",
            "4 0 obj%comment\n(four)",
            "4 0 obj\x0c(four)",
        ] {
            let entries = ["1 0 obj", "2 0 obj", "3 0 obj", "/Kids"];
            let mut data = build_pdf_with_xref_at(&[CATALOG, PAGES, PAGE], &entries);
            data.extend_from_slice(object.as_bytes());
            let doc = PdfDocument::from_bytes(data).unwrap();
            assert_eq!(
                resolve_plain(&doc, 4).unwrap(),
                PdfObject::String(b"four".to_vec()),
                "{object:?}"
            );
        }
    }

    #[test]
    fn test_the_last_header_of_a_number_is_the_one_found() {
        let objects = [CATALOG, PAGES, PAGE, ("4 0", "(old)"), ("4 0", "(new)")];
        let data = build_pdf_with_xref_at(&objects, &["1 0 obj", "2 0 obj", "3 0 obj", "/Kids"]);
        let doc = PdfDocument::from_bytes(data).unwrap();
        assert_eq!(
            resolve_plain(&doc, 4).unwrap(),
            PdfObject::String(b"new".to_vec())
        );
    }

    #[test]
    fn test_an_object_the_file_holds_nowhere_resolves_to_null() {
        let wraps_to_four = ("4294967300 0", "(not object four)");
        for entry in ["3 0 obj", "/Kids", "4294967300 0 obj"] {
            let objects = [CATALOG, PAGES, PAGE, wraps_to_four];
            let data = build_pdf_with_xref_at(&objects, &["1 0 obj", "2 0 obj", "3 0 obj", entry]);
            let doc = PdfDocument::from_bytes(data).unwrap();
            for _ in 0..2 {
                assert_not_in_the_file(&doc, 4);
            }
        }
    }

    #[test]
    fn test_a_damaged_object_under_its_own_header_is_an_error() {
        for entry in ["4 0 obj", "3 0 obj"] {
            let objects = [CATALOG, PAGES, PAGE, ("4 0", "<< (not a name) 1 >>")];
            let data = build_pdf_with_xref_at(&objects, &["1 0 obj", "2 0 obj", "3 0 obj", entry]);
            let doc = PdfDocument::from_bytes(data).unwrap();
            assert!(resolve_plain(&doc, 4).is_err(), "entry at {entry}");
        }
    }

    #[test]
    fn test_the_header_index_is_built_once_and_only_after_a_mismatch() {
        let objects = [CATALOG, PAGES, PAGE, ("4 0", "(four)"), ("5 0", "(five)")];
        let right = ["1 0 obj", "2 0 obj", "3 0 obj", "4 0 obj", "5 0 obj"];
        let wrong = ["1 0 obj", "2 0 obj", "3 0 obj", "5 0 obj", "/Kids", "/Kids"];
        for (entries, builds) in [(&right[..], 0), (&wrong[..], 1)] {
            let data = build_pdf_with_xref_at(&objects, entries);
            let doc = PdfDocument::from_bytes(data).unwrap();
            let built = header_index_builds(|| {
                for _ in 0..2 {
                    for obj_num in 1..=entries.len() as u32 {
                        resolve_plain(&doc, obj_num).unwrap();
                    }
                    doc.objects.write().unwrap().clear();
                }
            });
            assert_eq!(built, builds, "{entries:?}");
        }
        let packed = PdfDocument::from_bytes(build_objstm_pdf_with_first_padding()).unwrap();
        let built = header_index_builds(|| {
            for obj_num in 1..=5 {
                resolve_plain(&packed, obj_num).unwrap();
            }
        });
        assert_eq!(built, 0, "object stream");
    }

    fn build_objstm_with_index(n: usize, index: &str, bodies: &str) -> Vec<u8> {
        stream_body(
            &format!("/Type /ObjStm /N {n} /First {}", index.len()),
            format!("{index}{bodies}").as_bytes(),
        )
    }

    #[test]
    fn test_an_object_in_an_object_stream_is_found_by_the_number_of_its_pair() {
        let container = build_objstm_with_index(4, "6 0 5 2 7 4 7 6 ", "6 5 1 2 ");
        let packed = |entries: &[(u8, u8, u8)]| {
            let data = build_packed_pdf(&[(1, b"null"), (4, &container)], entries);
            PdfDocument::from_bytes(data).unwrap()
        };
        let doc = packed(&[(5, 4, 0), (6, 4, 1), (7, 4, 3)]);
        for (obj_num, value) in [(5, 5), (6, 6), (7, 2)] {
            assert_eq!(
                resolve_plain(&doc, obj_num).unwrap(),
                PdfObject::Integer(value),
                "object {obj_num}"
            );
        }
        for wrong_index in [0, 9] {
            let doc = packed(&[(7, 4, wrong_index)]);
            assert_eq!(resolve_plain(&doc, 7).unwrap(), PdfObject::Integer(1));
        }
    }

    #[test]
    fn test_an_object_its_object_stream_does_not_hold_is_found_by_its_header() {
        let container = build_objstm_with_index(1, "6 0 ", "6");
        let mut data = build_packed_pdf(
            &[(1, b"null"), (4, &container)],
            &[(5, 4, 0), (6, 4, 0), (7, 4, 0)],
        );
        data.extend_from_slice(b"5 0 obj\n(five)\nendobj\n");
        let doc = PdfDocument::from_bytes(data).unwrap();
        assert_eq!(
            resolve_plain(&doc, 5).unwrap(),
            PdfObject::String(b"five".to_vec())
        );
        assert_eq!(resolve_plain(&doc, 6).unwrap(), PdfObject::Integer(6));
        assert_not_in_the_file(&doc, 7);
    }

    #[test]
    fn test_an_index_past_the_pairs_reports_the_requested_object() {
        let container = build_objstm_with_index(1, "6 0 ", "6");
        let data = build_packed_pdf(&[(1, b"null"), (4, &container)], &[(5, 4, 3)]);
        let doc = PdfDocument::from_bytes(data).unwrap();
        let error = resolve_plain(&doc, 5).unwrap_err();
        assert!(
            matches!(
                error,
                JustPdfError::ObjectNotFound {
                    obj_num: 5,
                    gen_num: 0
                }
            ),
            "{error}"
        );
    }

    #[test]
    fn test_an_object_found_by_its_header_is_decrypted_with_the_identity_it_has_there() {
        let (state, encrypt_text) = rc4_with_the_empty_password();
        let object = |num: u32, gen_num: u16| {
            let secret = PdfObject::String(format!("secret {num}").into_bytes());
            let sealed = crypto::encrypt_object(&secret, &state, num, gen_num).unwrap();
            let mut text = format!("{num} {gen_num} obj\n").into_bytes();
            crate::writer::serialize::serialize_object(&mut text, &sealed).unwrap();
            text.extend_from_slice(b"\nendobj\n");
            text
        };
        let data = encrypted_stream_data(&state, 4, b"8 0 (secret 8)".to_vec());
        let container = stream_body("/Type /ObjStm /N 1 /First 4", &data);
        let mut data = build_packed_pdf_with(
            "/Encrypt 6 0 R /ID [(0123456789abcdef) (0123456789abcdef)]",
            &[(1, b"null"), (4, &container), (6, &encrypt_text)],
            &[(5, 4, 0), (7, 4, 0), (8, 4, 0)],
        );
        data.extend_from_slice(&object(5, 0));
        data.extend_from_slice(&object(7, 2));
        let doc = PdfDocument::from_bytes(data).unwrap();
        for obj_num in [5, 7, 8] {
            assert_eq!(
                resolve_plain(&doc, obj_num).unwrap(),
                PdfObject::String(format!("secret {obj_num}").into_bytes())
            );
        }
    }

    #[test]
    fn test_an_encryption_dictionary_at_a_wrong_offset_is_found_by_its_header() {
        let zeros = "0".repeat(64);
        let encrypt = format!(
            "<< /Filter /Standard /V 2 /R 3 /Length 128 /O <{zeros}> /U <{zeros}> /P -4 >>"
        );
        let pdf = String::from_utf8(build_encrypted_pdf(&encrypt, false)).unwrap();
        let entry = |header: &str| format!("{:010} 00000 n", pdf.find(header).unwrap());
        let wrong = pdf.replace(&entry("4 0 obj"), &entry("3 0 obj"));
        assert_ne!(wrong, pdf);
        let doc = PdfDocument::from_bytes(wrong.into_bytes()).unwrap();
        assert_eq!(doc.security_state().unwrap().encrypt_dict.v, 2);
    }

    #[test]
    fn test_objects_found_by_number_do_not_reread_the_index_for_each() {
        let count = 200u8;
        let numbers = 10..10 + count;
        let index: String = numbers.clone().map(|num| format!("{num} 0 ")).collect();
        let container = build_objstm_with_index(count.into(), &index, "42 ");
        let packed: Vec<(u8, u8, u8)> = numbers
            .clone()
            .map(|num| (num, 4, 9 + count - num))
            .collect();
        let data = build_packed_pdf(&[(1, b"null"), (4, &container)], &packed);
        let doc = PdfDocument::from_bytes(data).unwrap();
        let reads = counted(&OBJ_STREAM_PAIR_READS, || {
            for num in numbers {
                assert_eq!(
                    resolve_plain(&doc, num.into()).unwrap(),
                    PdfObject::Integer(42)
                );
            }
        });
        let all_pairs_each_time = usize::from(count) * usize::from(count);
        assert!(
            (1..all_pairs_each_time).contains(&reads),
            "{reads} pairs read"
        );
    }

    #[test]
    fn test_open_minimal_pdf() {
        let data = build_minimal_pdf();
        let doc = PdfDocument::from_bytes(data).unwrap();

        assert_eq!(doc.version, (1, 4));
        assert!(doc.object_count() > 0);
        assert!(!doc.is_encrypted());

        // Resolve catalog
        let catalog_ref = doc.catalog_ref().unwrap().clone();
        let catalog = doc.resolve(&catalog_ref).unwrap();
        match &catalog {
            PdfObject::Dict(d) => {
                assert_eq!(d.get_name(b"Type"), Some(b"Catalog".as_slice()));
            }
            _ => panic!("expected dict for catalog"),
        }
    }

    #[test]
    fn test_not_pdf() {
        let result = PdfDocument::from_bytes(b"Hello World, not a PDF".to_vec());
        assert!(result.is_err());
    }

    #[test]
    fn test_empty_file() {
        let result = PdfDocument::from_bytes(vec![]);
        assert!(result.is_err());
    }

    #[test]
    fn test_truncated_pdf() {
        let result = PdfDocument::from_bytes(b"%PDF-1.4\n".to_vec());
        assert!(result.is_err());
    }

    #[test]
    fn test_unencrypted_pdf_is_authenticated() {
        let data = build_minimal_pdf();
        let doc = PdfDocument::from_bytes(data).unwrap();
        assert!(!doc.is_encrypted());
        assert!(doc.is_authenticated());
    }

    // -----------------------------------------------------------------------
    // LRU cache tests
    // -----------------------------------------------------------------------

    #[test]
    fn test_lru_cache_insert_and_get() {
        let mut cache = LruCache::new(3);
        cache.insert("a", 1);
        cache.insert("b", 2);
        cache.insert("c", 3);
        assert_eq!(cache.len(), 3);
        assert_eq!(cache.get(&"a"), Some(&1));
        assert_eq!(cache.get(&"b"), Some(&2));
        assert_eq!(cache.get(&"c"), Some(&3));
    }

    #[test]
    fn test_lru_cache_eviction() {
        let mut cache = LruCache::new(3);
        cache.insert("a", 1);
        cache.insert("b", 2);
        cache.insert("c", 3);
        // Cache is full. Inserting a 4th should evict the LRU ("a").
        cache.insert("d", 4);
        assert_eq!(cache.len(), 3);
        assert_eq!(cache.get(&"a"), None); // evicted
        assert_eq!(cache.get(&"b"), Some(&2));
        assert_eq!(cache.get(&"c"), Some(&3));
        assert_eq!(cache.get(&"d"), Some(&4));
    }

    #[test]
    fn test_lru_cache_access_promotes() {
        let mut cache = LruCache::new(3);
        cache.insert("a", 1);
        cache.insert("b", 2);
        cache.insert("c", 3);
        // Access "a" to promote it — now "b" is the LRU.
        assert_eq!(cache.get(&"a"), Some(&1));
        cache.insert("d", 4);
        assert_eq!(cache.get(&"b"), None); // "b" was evicted, not "a"
        assert_eq!(cache.get(&"a"), Some(&1));
    }

    #[test]
    fn test_lru_cache_update_existing() {
        let mut cache = LruCache::new(3);
        cache.insert("a", 1);
        cache.insert("a", 10);
        assert_eq!(cache.len(), 1);
        assert_eq!(cache.get(&"a"), Some(&10));
    }

    #[test]
    fn test_lru_cache_clear() {
        let mut cache = LruCache::new(3);
        cache.insert("a", 1);
        cache.insert("b", 2);
        cache.clear();
        assert_eq!(cache.len(), 0);
        assert_eq!(cache.get(&"a"), None);
    }

    #[test]
    fn test_lru_cache_set_capacity_shrinks() {
        let mut cache = LruCache::new(5);
        for i in 0..5 {
            cache.insert(i, i * 10);
        }
        assert_eq!(cache.len(), 5);
        // Shrink capacity — should evict the 3 LRU entries (0, 1, 2).
        cache.set_capacity(2);
        assert_eq!(cache.len(), 2);
        assert_eq!(cache.get(&0), None);
        assert_eq!(cache.get(&1), None);
        assert_eq!(cache.get(&2), None);
        // Most recent two should survive.
        assert!(cache.get(&3).is_some() || cache.get(&4).is_some());
    }

    // -----------------------------------------------------------------------
    // PdfDocument cache integration tests
    // -----------------------------------------------------------------------

    #[test]
    fn test_set_cache_capacity() {
        let data = build_minimal_pdf();
        let mut doc = PdfDocument::from_bytes(data).unwrap();

        // Resolve all 3 objects to fill the cache.
        for obj_num in 1..=3u32 {
            let iref = IndirectRef {
                obj_num,
                gen_num: 0,
            };
            doc.resolve(&iref).unwrap();
        }
        assert_eq!(doc.cached_object_count(), 3);

        // Shrink capacity to 1 — should evict 2 entries.
        doc.set_cache_capacity(1);
        assert_eq!(doc.cached_object_count(), 1);
    }

    #[test]
    fn test_lru_cache_hit_miss_on_document() {
        let data = build_minimal_pdf();
        let mut doc = PdfDocument::from_bytes(data).unwrap();
        doc.set_cache_capacity(2);

        let ref1 = IndirectRef {
            obj_num: 1,
            gen_num: 0,
        };
        let ref2 = IndirectRef {
            obj_num: 2,
            gen_num: 0,
        };
        let ref3 = IndirectRef {
            obj_num: 3,
            gen_num: 0,
        };

        // Resolve 1 and 2 — both cached.
        doc.resolve(&ref1).unwrap();
        doc.resolve(&ref2).unwrap();
        assert_eq!(doc.cached_object_count(), 2);

        // Resolving 3 should evict ref1 (LRU).
        doc.resolve(&ref3).unwrap();
        assert_eq!(doc.cached_object_count(), 2);
        assert!(!doc.objects.read().unwrap().contains_key(&ref1));
        assert!(doc.objects.read().unwrap().contains_key(&ref2));
        assert!(doc.objects.read().unwrap().contains_key(&ref3));

        // Re-resolving ref1 should work (re-parsed from data).
        doc.resolve(&ref1).unwrap();
        assert!(doc.objects.read().unwrap().contains_key(&ref1));
    }

    #[test]
    fn a_stream_resolved_without_data_is_cached_whole() {
        let stream = (
            "3 0",
            "<< /Length 4 /Kind /Test >>\nstream\nabcd\nendstream",
        );
        let bytes = build_pdf_with_xref_at(
            &[CATALOG, PAGES, stream],
            &["1 0 obj", "2 0 obj", "3 0 obj"],
        );
        let doc = PdfDocument::from_bytes(bytes).unwrap();
        let iref = IndirectRef {
            obj_num: 3,
            gen_num: 0,
        };
        let data_of = |obj: PdfObject| match obj {
            PdfObject::Stream { dict, data } => {
                assert_eq!(dict.get_name(b"Kind"), Some(b"Test".as_slice()));
                data
            }
            other => panic!("expected a stream, got {other:?}"),
        };
        assert!(data_of(doc.resolve_without_data(&iref).unwrap()).is_empty());
        assert!(doc.objects.read().unwrap().contains_key(&iref));
        assert_eq!(data_of(doc.resolve(&iref).unwrap()), b"abcd");
        assert!(data_of(doc.resolve_without_data(&iref).unwrap()).is_empty());
    }

    #[test]
    fn test_object_stream_caching() {
        let data = build_minimal_pdf();
        let doc = PdfDocument::from_bytes(data).unwrap();
        // The minimal PDF uses normal (non-compressed) objects, so the
        // decoded_obj_streams cache should be empty.
        assert_eq!(doc.decoded_obj_streams.read().unwrap().len(), 0);

        // Verify the cache exists and is functional by inserting directly.
        doc.decoded_obj_streams
            .write()
            .unwrap()
            .insert(42, Ok(ObjStm::new(vec![1, 2, 3], 0, 0)));
        assert!(doc.decoded_obj_streams.read().unwrap().contains_key(&42));
        assert_eq!(
            &doc.decoded_obj_streams
                .read()
                .unwrap()
                .get(&42)
                .unwrap()
                .as_ref()
                .unwrap()
                .decoded,
            &[1, 2, 3]
        );

        // Authentication clear should also clear the stream cache.
        doc.decoded_obj_streams
            .write()
            .unwrap()
            .insert(99, Ok(ObjStm::new(vec![4, 5, 6], 0, 0)));
        // Simulate what authenticate() does:
        doc.objects.write().unwrap().clear();
        doc.decoded_obj_streams.write().unwrap().clear();
        assert_eq!(doc.decoded_obj_streams.read().unwrap().len(), 0);
    }

    #[cfg(feature = "mmap")]
    #[test]
    fn test_mmap_truncated_file() {
        use std::io::Write;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("doc.pdf");
        {
            let mut f = std::fs::File::create(&path).unwrap();
            // Write just the PDF header, not a complete PDF
            f.write_all(b"%PDF-1.4\n").unwrap();
        }
        let result = PdfDocument::open_mmap(&path);
        // Should be an error, not a panic
        assert!(result.is_err());
    }

    #[cfg(feature = "mmap")]
    #[test]
    fn test_mmap_empty_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("doc.pdf");
        {
            std::fs::File::create(&path).unwrap();
        }
        let result = PdfDocument::open_mmap(&path);
        // Should be an error, not a panic
        assert!(result.is_err());
    }

    #[cfg(feature = "mmap")]
    #[test]
    fn test_open_mmap() {
        use std::io::Write;
        // Write a minimal PDF to a temp file and open with mmap.
        let data = build_minimal_pdf();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("doc.pdf");
        {
            let mut f = std::fs::File::create(&path).unwrap();
            f.write_all(&data).unwrap();
        }
        let doc = PdfDocument::open_mmap(&path).unwrap();
        assert_eq!(doc.version, (1, 4));
        assert!(!doc.is_encrypted());

        let catalog_ref = doc.catalog_ref().unwrap().clone();
        let catalog = doc.resolve(&catalog_ref).unwrap();
        match &catalog {
            PdfObject::Dict(d) => {
                assert_eq!(d.get_name(b"Type"), Some(b"Catalog".as_slice()));
            }
            _ => panic!("expected dict for catalog"),
        }
    }

    #[test]
    fn extracting_text_does_not_keep_the_images_a_page_draws() {
        let objects = [
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 9 9] /Contents 4 0 R \
             /Resources << /XObject << /Im 5 0 R >> >> >>",
            "<< /Length 6 >>\nstream\n/Im Do\nendstream",
            "<< /Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray \
             /BitsPerComponent 8 /Length 1 >>\nstream\nx\nendstream",
        ];
        let mut pdf = b"%PDF-1.7\n".to_vec();
        let mut xref = "xref\n0 6\n0000000000 65535 f \n".to_string();
        for (num, body) in (1..).zip(objects) {
            xref += &format!("{:010} 00000 n \n", pdf.len());
            pdf.extend_from_slice(format!("{num} 0 obj\n{body}\nendobj\n").as_bytes());
        }
        let xref_at = pdf.len();
        pdf.extend_from_slice(
            format!("{xref}trailer\n<< /Size 6 /Root 1 0 R >>\nstartxref\n{xref_at}\n%%EOF\n")
                .as_bytes(),
        );
        let doc = PdfDocument::from_bytes(pdf).unwrap();
        let page = crate::page::get_page(&doc, 0).unwrap();
        crate::text::extract_page_text(&doc, &page).unwrap();

        let kept = |obj_num| {
            let r = IndirectRef {
                obj_num,
                gen_num: 0,
            };
            doc.objects.read().unwrap().contains_key(&r)
        };
        assert!(kept(4));
        assert!(!kept(5));
    }
}

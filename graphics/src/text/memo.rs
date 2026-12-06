//! A shape memo in front of the process-global [`FontSystem`] write lock.
//!
//! [`Paragraph::with_text`] and [`Paragraph::with_spans`] take
//! `text::font_system().write()` across `Buffer::new` + `set_size` +
//! `set_wrap` + `set_text` + `align`, so every layout pass on every thread
//! queues on one writer. This module keys the *inputs* of that work and hands
//! back an `Arc` clone of a previous result, so a repeated shape takes no lock
//! at all: a lookup is a sharded `RwLock::read`, which readers hold
//! concurrently.
//!
//! Three properties make it safe to keep on unconditionally:
//!
//! * **The key covers every input `cosmic_text` is given**, including the
//!   [`FontSystem`]'s version, so loading a font retires every entry shaped
//!   before it.
//! * **Recency never needs a write.** A hit marks its entry `used` with one
//!   relaxed atomic store, which `&Entry` allows under the read lock. An
//!   eviction sweep then keeps what has been used since the last sweep -- the
//!   same second-chance policy as [`crate::text::Cache::trim`], which is what
//!   iced already does for the renderer-side text cache.
//! * **It is bounded by bytes.** Each [`Memo`] carries a byte budget over
//!   the estimated retained size of its shapes ([`Weigh`]); an insert that
//!   takes it over sweeps shards in turn until it is back under three
//!   quarters, and a shape too big for an eighth of it is handed back but
//!   never kept. [`SHARDS`] * `SHARD_CAPACITY` still caps the entry count.
//!
//! [`FontSystem`]: crate::text::FontSystem
//! [`Paragraph::with_text`]: crate::text::Paragraph
//! [`Paragraph::with_spans`]: crate::text::Paragraph

use crate::core::alignment;
use crate::core::text::{Alignment, LineHeight, Shaping, Wrapping};
use crate::core::{Color, Font, Pixels, Size};

use rustc_hash::FxBuildHasher;
use std::collections::HashMap;
use std::sync::atomic::{
    AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering,
};
use std::sync::{Arc, OnceLock, RwLock};

/// The current [`crate::text::Version`] of the global font system, mirrored
/// into an atomic so neither a memo hit nor a paragraph comparison needs a
/// lock on the font system itself.
///
/// `FontSystem::load_font` bumps both, under the write lock it already holds.
static FONT_VERSION: AtomicU32 = AtomicU32::new(0);

/// Records that the global font system's version advanced.
pub(crate) fn bump_font_version(version: u32) {
    FONT_VERSION.store(version, Ordering::Release);
}

/// Returns the mirrored font system version.
pub(crate) fn font_version() -> u32 {
    FONT_VERSION.load(Ordering::Acquire)
}

/// The file the running totals are appended to, named by
/// `WB_ICED_TEXT_MEMO_STATS`. Unset -- the normal case -- costs one
/// already-initialized `OnceLock` read per lookup and nothing else.
///
/// A FILE and not stderr because `libtest` captures a test thread's
/// `eprintln!` and throws it away unless the test fails.
fn stats_sink() -> Option<&'static str> {
    static SINK: OnceLock<Option<String>> = OnceLock::new();

    SINK.get_or_init(|| std::env::var("WB_ICED_TEXT_MEMO_STATS").ok())
        .as_deref()
}

static HITS: AtomicU64 = AtomicU64::new(0);
static MISSES: AtomicU64 = AtomicU64::new(0);
static EVICTED: AtomicU64 = AtomicU64::new(0);
static HERD: AtomicU64 = AtomicU64::new(0);

/// How often the running totals are appended under `WB_ICED_TEXT_MEMO_STATS`.
const STATS_EVERY: u64 = 20_000;

/// Returns the running `(hits, misses)` totals of the memo.
pub fn stats() -> (u64, u64) {
    (HITS.load(Ordering::Relaxed), MISSES.load(Ordering::Relaxed))
}

/// Records that an eviction sweep dropped `count` entries.
fn record_eviction(count: usize) {
    if stats_sink().is_none() {
        return;
    }

    let _ = EVICTED.fetch_add(count as u64, Ordering::Relaxed);
}

/// Records a miss that shaped a key another thread had already shaped: work
/// the lock serialized twice.
fn record_herd() {
    if stats_sink().is_none() {
        return;
    }

    let _ = HERD.fetch_add(1, Ordering::Relaxed);
}

fn record(hit: bool) {
    let Some(sink) = stats_sink() else {
        return;
    };

    let _ = if hit {
        HITS.fetch_add(1, Ordering::Relaxed)
    } else {
        MISSES.fetch_add(1, Ordering::Relaxed)
    };

    let (hits, misses) = stats();

    if (hits + misses) % STATS_EVERY != 0 {
        return;
    }

    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(sink)
    {
        use std::io::Write;

        let _ = writeln!(
            file,
            "hits={hits} misses={misses} rate={:.1}% \
             evicted={evicted} herd={herd}",
            100.0 * hits as f64 / (hits + misses).max(1) as f64,
            evicted = EVICTED.load(Ordering::Relaxed),
            herd = HERD.load(Ordering::Relaxed),
        );
    }
}

/// A `f32` keyed by its bit pattern, so `NaN` and `-0.0` are distinct keys
/// rather than unhashable or wrongly-equal ones.
type Bits = u32;

fn bits(value: f32) -> Bits {
    value.to_bits()
}

fn line_height_key(line_height: LineHeight) -> (u8, Bits) {
    match line_height {
        LineHeight::Absolute(Pixels(px)) => (0, bits(px)),
        LineHeight::Relative(factor) => (1, bits(factor)),
    }
}

/// The shaping inputs of one span of a rich paragraph.
///
/// Only the fields `with_spans` actually feeds to `set_rich_text` are keyed:
/// text, font, size, line height and colour. `link`, `highlight`, `padding`,
/// `underline` and `strikethrough` never reach `cosmic_text`, so they cannot
/// change the shaped result.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) struct SpanKey {
    text: String,
    font: Option<Font>,
    size: Option<Bits>,
    line_height: Option<(u8, Bits)>,
    color: Option<[u8; 4]>,
}

impl SpanKey {
    pub(crate) fn new<Link>(span: &crate::core::text::Span<'_, Link>) -> Self {
        Self {
            text: span.text.to_string(),
            font: span.font,
            size: span.size.map(|Pixels(px)| bits(px)),
            line_height: span.line_height.map(line_height_key),
            color: span.color.map(Color::into_rgba8),
        }
    }
}

/// Which shaping path produced an entry, so two results that could share a
/// content string never share a key.
///
/// `Rich` is separate from `Plain` because `with_spans` always asks
/// `cosmic_text` for `Shaping::Advanced` and carries per-span metadata, so
/// the two are not interchangeable even for one span of plain text.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Kind {
    Plain,
    Rich,
}

/// Every input that can change a shaped paragraph.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) struct Key {
    kind: Kind,
    /// Set on an entry produced by `resize` -- `set_size` + `align` over an
    /// existing buffer -- so a fresh shape is never answered by one, and the
    /// two key spaces cannot contaminate each other.
    resized: bool,
    content: String,
    spans: Vec<SpanKey>,
    font: Font,
    size: Bits,
    line_height: (u8, Bits),
    bounds: (Bits, Bits),
    align_x: Alignment,
    align_y: alignment::Vertical,
    shaping: Shaping,
    wrapping: Wrapping,
    version: u32,
}

impl Key {
    /// Builds the key of a plain paragraph.
    pub(crate) fn plain(text: &crate::core::text::Text<&str>) -> Self {
        Self {
            kind: Kind::Plain,
            content: text.content.to_owned(),
            ..Self::common(
                text.font,
                text.size,
                text.line_height,
                text.bounds,
                text.align_x,
                text.align_y,
                text.shaping,
                text.wrapping,
            )
        }
    }

    /// Builds the key of a rich paragraph.
    pub(crate) fn rich<Link>(
        text: &crate::core::text::Text<&[crate::core::text::Span<'_, Link>]>,
    ) -> Self {
        Self {
            kind: Kind::Rich,
            spans: text.content.iter().map(SpanKey::new).collect(),
            ..Self::common(
                text.font,
                text.size,
                text.line_height,
                text.bounds,
                text.align_x,
                text.align_y,
                text.shaping,
                text.wrapping,
            )
        }
    }

    /// Builds the key the same paragraph has once it is resized to `bounds`.
    ///
    /// `set_size` + `align` re-break the lines of a buffer whose text, attrs
    /// and metrics are unchanged, so the result depends on the new bounds and
    /// not on the bounds the paragraph was first shaped at -- which is why
    /// this overwrites the original bounds instead of keying both.
    pub(crate) fn resized(&self, bounds: Size) -> Self {
        Self {
            resized: true,
            bounds: (bits(bounds.width), bits(bounds.height)),
            ..self.clone()
        }
    }

    /// The heap the key itself retains once published: its `Arc` chunk
    /// (two counts and the key) plus the content and span texts it owns,
    /// each allocation as [`chunk`] counts it.
    fn weight(&self) -> usize {
        chunk(2 * std::mem::size_of::<usize>() + std::mem::size_of::<Self>())
            + chunk(self.content.capacity())
            + vec_bytes(&self.spans)
            + self
                .spans
                .iter()
                .map(|span| chunk(span.text.capacity()))
                .sum::<usize>()
    }

    /// Whether this key belongs to a rich paragraph's key space.
    pub(crate) fn is_rich(&self) -> bool {
        self.kind == Kind::Rich
    }

    #[allow(clippy::too_many_arguments)]
    fn common(
        font: Font,
        size: Pixels,
        line_height: LineHeight,
        bounds: Size,
        align_x: Alignment,
        align_y: alignment::Vertical,
        shaping: Shaping,
        wrapping: Wrapping,
    ) -> Self {
        Self {
            kind: Kind::Plain,
            resized: false,
            content: String::new(),
            spans: Vec::new(),
            font,
            size: bits(size.0),
            line_height: line_height_key(line_height),
            bounds: (bits(bounds.width), bits(bounds.height)),
            align_x,
            align_y,
            shaping,
            wrapping,
            version: font_version(),
        }
    }
}

/// How many shards the memo is split across, so a lookup rarely contends.
pub(crate) const SHARDS: usize = 32;

/// How many entries one shard holds before an eviction sweep runs.
///
/// `SHARDS * SHARD_CAPACITY` bounds the memo at 16384 paragraphs, and a sweep
/// leaves a shard at most half full, so the bound holds even when every entry
/// claims recent use. An entry a live paragraph also holds costs the memo one
/// pointer, not a second buffer.
const SHARD_CAPACITY: usize = 512;

/// A memoized shape, plus the one bit an eviction sweep reads.
///
/// `used` is an atomic so a HIT can set it through the `&Entry` a read lock
/// hands out: making recency a write would put every lookup back behind a
/// writer, which is the cost this module exists to remove.
pub(crate) struct Entry<T> {
    value: Arc<T>,
    used: AtomicBool,
    /// What the entry was weighed at when published, key included.
    bytes: usize,
}

pub(crate) type Shard<T> = RwLock<HashMap<Arc<Key>, Entry<T>, FxBuildHasher>>;

/// The byte budget of one process-global memo (plain or rich): the
/// estimated retained size of every shape it holds, keys included.
pub(crate) const BUDGET: usize = 16 << 20;

/// What a memoized value retains on the heap, as the byte budget counts it.
pub(crate) trait Weigh {
    /// The estimated bytes the value keeps alive while the memo holds it.
    fn weight(&self) -> usize;
}

/// One memo: its shards plus the running weight the byte budget reads.
pub(crate) struct Memo<T> {
    shards: [Shard<T>; SHARDS],
    /// The sum of every held entry's `bytes`.
    bytes: AtomicUsize,
    /// The shard the next byte trim starts at, so trims rotate.
    cursor: AtomicUsize,
    budget: usize,
}

impl<T> Memo<T> {
    /// An empty memo holding at most `budget` estimated bytes; usable in a
    /// `static`.
    pub(crate) const fn new(budget: usize) -> Self {
        Self {
            shards: [const { RwLock::new(HashMap::with_hasher(FxBuildHasher)) };
                SHARDS],
            bytes: AtomicUsize::new(0),
            cursor: AtomicUsize::new(0),
            budget,
        }
    }

    /// The estimated bytes the memo holds now.
    pub(crate) fn bytes(&self) -> usize {
        self.bytes.load(Ordering::Relaxed)
    }

    /// The largest single entry it keeps: an eighth of the budget, so one
    /// huge shape can never evict the rest of the memo.
    fn max_entry(&self) -> usize {
        self.budget / 8
    }
}

/// What one heap allocation of `bytes` really occupies: a malloc chunk
/// carries an 8-byte header, is rounded up to 16 bytes and is at least 32
/// (glibc's layout; other allocators are within a few bytes of it). An
/// empty allocation costs nothing.
pub(crate) const fn chunk(bytes: usize) -> usize {
    if bytes == 0 {
        0
    } else {
        let rounded = (bytes + 8 + 15) & !15;

        if rounded < 32 { 32 } else { rounded }
    }
}

/// The chunk a `Vec`'s buffer occupies: its CAPACITY, not its length, since
/// a vector grown by pushes keeps up to twice what it holds.
pub(crate) fn vec_bytes<T>(vec: &Vec<T>) -> usize {
    chunk(vec.capacity() * std::mem::size_of::<T>())
}

/// What a `std` `HashMap` slot costs per entry: the slot itself plus its
/// control byte, over the table's load. A table runs between 7/16 and 7/8
/// full and the memo's shards never shrink after a sweep, so an entry is
/// charged at a load of one half.
pub(crate) const fn slot_bytes<K, V>() -> usize {
    2 * (std::mem::size_of::<(K, V)>() + 1)
}

/// What a `std` `BTreeMap` of `count` entries of `entry` bytes occupies when
/// filled in ascending order, as `cosmic_text` fills a line's attribute
/// spans: an 11-entry leaf splits 6 left, 1 up, the rest right, so past the
/// first leaf each holds 7 entries; past one leaf, internal nodes (a leaf
/// plus 12 edges) hold up to 7 leaves each.
pub(crate) fn btree_bytes(count: usize, entry: usize) -> usize {
    /// Entries per node (`std`'s `B` = 6, so `2B - 1`).
    const NODE: usize = 11;

    let leaf = chunk(NODE * entry + 16);
    let leaves = match count {
        0 => 0,
        1..=NODE => 1,
        _ => 1 + (count - NODE).div_ceil(7),
    };
    let internal = if leaves > 1 { leaves.div_ceil(7) } else { 0 };

    leaves * leaf + internal * chunk(NODE * entry + 16 + 12 * 8)
}

/// What a shaped [`cosmic_text::Buffer`] retains on the heap, chunk by
/// chunk: its line vector, and per line its text, attribute spans (a
/// B-tree of 11-entry nodes), shaped spans, words and glyphs, and laid-out
/// lines and glyphs -- each vector by capacity, each allocation with its
/// malloc overhead. Only a line's text is counted by length, its capacity
/// not being visible; `cosmic_text` builds it to size.
///
/// WGUI-D967: counting lengths alone missed half the real retention (a
/// mallinfo2 delta read 2.15x the estimate for hex-dump rows); the
/// `memo_heap` integration test holds this within budget on the real heap.
///
/// [`cosmic_text::Buffer`]: crate::text::cosmic_text::Buffer
pub(crate) fn buffer_weight(
    buffer: &crate::text::cosmic_text::Buffer,
) -> usize {
    use crate::text::cosmic_text as ct;
    use std::mem::size_of;

    let lines = buffer
        .lines
        .iter()
        .map(|line| {
            let spans = line.attrs_list().spans_iter();
            let (count, features) =
                spans.fold((0_usize, 0), |(n, f), (_, attrs)| {
                    (n + 1, f + vec_bytes(&attrs.font_features.features))
                });
            let attrs = btree_bytes(
                count,
                size_of::<(std::ops::Range<usize>, ct::AttrsOwned)>(),
            ) + features;

            let shaped = line.shape_opt().map_or(0, |shape| {
                vec_bytes(&shape.spans)
                    + shape
                        .spans
                        .iter()
                        .map(|span| {
                            vec_bytes(&span.words)
                                + span
                                    .words
                                    .iter()
                                    .map(|word| vec_bytes(&word.glyphs))
                                    .sum::<usize>()
                        })
                        .sum::<usize>()
            });

            let laid = line.layout_opt().map_or(0, |lines| {
                vec_bytes(lines)
                    + lines
                        .iter()
                        .map(|laid| vec_bytes(&laid.glyphs))
                        .sum::<usize>()
            });

            chunk(line.text().len()) + attrs + shaped + laid
        })
        .sum::<usize>();

    vec_bytes(&buffer.lines) + lines
}

/// Looks `key` up without shaping anything.
pub(crate) fn get<T>(memo: &'static Memo<T>, key: &Key) -> Option<Arc<T>> {
    let shard = &memo.shards[shard_of(key)];
    let read = shard.read().expect("Read paragraph memo");

    let value = read.get(key).map(|entry| {
        entry.used.store(true, Ordering::Relaxed);

        Arc::clone(&entry.value)
    });

    drop(read);
    record(value.is_some());

    value
}

/// Publishes `value` under `key`, sweeping first if the shard is full, then
/// trimming the memo back under its byte budget if the entry took it over.
pub(crate) fn insert<T: Weigh>(
    memo: &'static Memo<T>,
    key: Arc<Key>,
    value: Arc<T>,
) {
    // A font loaded while this was being shaped retires the key before it is
    // ever published: the result belongs to a version the key does not name.
    if key.version != font_version() {
        return;
    }

    let bytes =
        value.weight() + key.weight() + slot_bytes::<Arc<Key>, Entry<T>>();

    // Too big to keep without crowding out the rest: shaped, never kept.
    if bytes > memo.max_entry() {
        return;
    }

    {
        let mut write = memo.shards[shard_of(&key)]
            .write()
            .expect("Write paragraph memo");

        if write.len() >= SHARD_CAPACITY {
            let freed = sweep(&mut write);
            let _ = memo.bytes.fetch_sub(freed, Ordering::Relaxed);
        }

        let entry = Entry {
            value,
            used: AtomicBool::new(true),
            bytes,
        };

        let _ = memo.bytes.fetch_add(bytes, Ordering::Relaxed);

        if let Some(old) = write.insert(key, entry) {
            let _ = memo.bytes.fetch_sub(old.bytes, Ordering::Relaxed);
            record_herd();
        }
    }

    if memo.bytes() > memo.budget {
        trim(memo, memo.budget / 4 * 3);
    }
}

/// Sweeps shards in turn, from where the last trim stopped, until the memo
/// weighs at most `target`. A sweep keeps only entries used since the last
/// one and clears their mark, so two rounds drop every entry nothing used
/// in between: with no concurrent hits the memo always ends at `target`.
/// One shard's write lock is held at a time, never two.
fn trim<T>(memo: &Memo<T>, target: usize) {
    for _ in 0..2 * SHARDS {
        if memo.bytes() <= target {
            return;
        }

        let shard = memo.cursor.fetch_add(1, Ordering::Relaxed) % SHARDS;
        let freed = sweep(
            &mut memo.shards[shard].write().expect("Write paragraph memo"),
        );

        let _ = memo.bytes.fetch_sub(freed, Ordering::Relaxed);
    }
}

/// Drops the entries of one shard that have not been used since the last
/// sweep, leaving the shard at most half full either way, and returns the
/// bytes it dropped.
fn sweep<T>(map: &mut HashMap<Arc<Key>, Entry<T>, FxBuildHasher>) -> usize {
    let before = map.len();
    let mut kept = 0;
    let mut freed = 0;

    map.retain(|_, entry| {
        let keep = entry.used.swap(false, Ordering::Relaxed)
            && kept < SHARD_CAPACITY / 2;

        if keep {
            kept += 1;
        } else {
            freed += entry.bytes;
        }

        keep
    });

    record_eviction(before - map.len());

    freed
}

/// Empties every shard and gives each one's table back to the allocator,
/// returning how many entries were dropped.
///
/// For a host that wants a later stretch of work to start from a fresh
/// process's state (a test runner serving many runs from one process):
/// whatever an earlier run shaped otherwise stays resident, up to the byte
/// budget, until enough newer shapes evict it. A shape a live `Paragraph`
/// still holds survives in that paragraph; the memo only drops its own
/// reference.
pub(crate) fn clear<T>(memo: &Memo<T>) -> usize {
    memo.shards
        .iter()
        .map(|shard| {
            let mut write = shard.write().expect("Write paragraph memo");
            let dropped = write.len();
            let freed: usize = write.values().map(|entry| entry.bytes).sum();

            write.clear();
            write.shrink_to_fit();
            let _ = memo.bytes.fetch_sub(freed, Ordering::Relaxed);

            dropped
        })
        .sum()
}

/// How many entries the memo holds.
pub(crate) fn len<T>(memo: &Memo<T>) -> usize {
    memo.shards
        .iter()
        .map(|shard| shard.read().expect("Read paragraph memo").len())
        .sum()
}

/// Looks `key` up, calling `shape` only on a miss.
///
/// `shape` is the original body of `with_text` / `with_spans`, lock and all,
/// and is handed the key so the result can remember what produced it. On a
/// hit nothing touches `font_system()`.
pub(crate) fn get_or_shape<T, F>(
    memo: &'static Memo<T>,
    key: Key,
    shape: F,
) -> Arc<T>
where
    T: Weigh,
    F: FnOnce(Arc<Key>) -> Arc<T>,
{
    if let Some(hit) = get(memo, &key) {
        return hit;
    }

    let key = Arc::new(key);
    let shaped = shape(Arc::clone(&key));

    insert(memo, key, Arc::clone(&shaped));

    shaped
}

fn shard_of(key: &Key) -> usize {
    use std::hash::{BuildHasher, RandomState};

    static HASHER: OnceLock<RandomState> = OnceLock::new();

    HASHER.get_or_init(RandomState::new).hash_one(key) as usize % SHARDS
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(content: &str, width: f32) -> Key {
        Key::plain(&crate::core::text::Text {
            content,
            bounds: Size::new(width, 100.0),
            size: Pixels(16.0),
            line_height: LineHeight::default(),
            font: Font::default(),
            align_x: Alignment::Default,
            align_y: alignment::Vertical::Top,
            shaping: Shaping::default(),
            wrapping: Wrapping::default(),
        })
    }

    fn entry(value: u32, used: bool) -> Entry<u32> {
        Entry {
            value: Arc::new(value),
            used: AtomicBool::new(used),
            bytes: 1,
        }
    }

    /// A test value weighs what it says.
    impl Weigh for u32 {
        fn weight(&self) -> usize {
            *self as usize
        }
    }

    fn leaked(budget: usize) -> &'static Memo<u32> {
        Box::leak(Box::new(Memo::new(budget)))
    }

    /// The sum the byte budget reads matches the entries actually held.
    fn held_bytes(memo: &Memo<u32>) -> usize {
        memo.shards
            .iter()
            .map(|shard| {
                shard
                    .read()
                    .expect("Read test shard")
                    .values()
                    .map(|entry| entry.bytes)
                    .sum::<usize>()
            })
            .sum()
    }

    /// WGUI-D967: the memo stays under its byte budget however many distinct
    /// shapes go through it, and its running total is the entries' own sum.
    #[test]
    fn the_memo_stays_under_its_byte_budget() {
        let budget = 1 << 20;
        let memo = leaked(budget);
        let weight = 16 << 10;
        let shapes = 4 * budget / weight;

        for i in 0..shapes {
            insert(
                memo,
                Arc::new(key("bytes", i as f32)),
                Arc::new(weight as u32),
            );

            assert!(memo.bytes() <= budget, "over budget after insert {i}");
            assert_eq!(memo.bytes(), held_bytes(memo));
        }

        assert!(len(memo) < shapes, "it held every distinct shape");
        assert!(len(memo) > 0, "it kept nothing");
    }

    /// A shape weighing more than an eighth of the budget is never kept.
    #[test]
    fn a_shape_too_big_for_the_budget_is_not_kept() {
        let memo = leaked(1 << 20);
        let key = key("huge", 1.0);

        insert(memo, Arc::new(key.clone()), Arc::new((1 << 20) / 8 + 1));

        assert!(get(memo, &key).is_none());
        assert_eq!(memo.bytes(), 0);
    }

    /// `clear` empties every shard, whichever one a key landed in, and a
    /// cleared key is a miss.
    #[test]
    fn a_clear_empties_every_shard() {
        let shards = leaked(BUDGET);

        for i in 0..SHARDS * 4 {
            insert(shards, Arc::new(key("clear", i as f32)), Arc::new(1));
        }

        assert_eq!(len(shards), SHARDS * 4);
        assert_eq!(clear(shards), SHARDS * 4, "clear reports what it dropped");
        assert_eq!(len(shards), 0);
        assert_eq!(shards.bytes(), 0, "clear gives back its bytes");
        assert!(get(shards, &key("clear", 0.0)).is_none());
        assert_eq!(clear(shards), 0, "a second clear finds nothing");
    }

    /// The eviction policy, which is the only thing standing between an
    /// unconditional memo and an unbounded one: a sweep keeps what has been
    /// used since the last sweep, and leaves the shard at most half full
    /// whatever the answer is.
    #[test]
    fn a_sweep_keeps_what_was_used_and_halves_the_shard() {
        let mut map = HashMap::with_hasher(FxBuildHasher);

        for i in 0..SHARD_CAPACITY {
            let _ = map.insert(
                Arc::new(key("sweep", i as f32)),
                entry(i as u32, i % 2 == 0),
            );
        }

        let _ = sweep(&mut map);

        assert_eq!(
            map.len(),
            SHARD_CAPACITY / 2,
            "half the entries were used, so half survive"
        );
        assert!(
            map.values().all(|entry| *entry.value % 2 == 0),
            "an entry that was not used since the last sweep is gone"
        );

        // Nothing was touched since, so the next sweep takes the rest: the
        // survivors' `used` flag was cleared by the sweep that kept them.
        let _ = sweep(&mut map);

        assert!(map.is_empty(), "a second chance is not a third one");
    }

    /// Every entry claiming recent use must still not grow the shard.
    #[test]
    fn a_sweep_bounds_a_shard_whose_every_entry_is_in_use() {
        let mut map = HashMap::with_hasher(FxBuildHasher);

        for i in 0..SHARD_CAPACITY * 2 {
            let _ = map
                .insert(Arc::new(key("busy", i as f32)), entry(i as u32, true));
        }

        let _ = sweep(&mut map);

        assert_eq!(map.len(), SHARD_CAPACITY / 2);
    }

    /// A hit must mark its entry, or the next sweep drops the hottest shape
    /// in the process.
    #[test]
    fn a_hit_marks_its_entry_used() {
        let shards = leaked(BUDGET);

        let key = key("marked", 1.0);

        insert(shards, Arc::new(key.clone()), Arc::new(7));

        {
            let shard = shards.shards[shard_of(&key)]
                .write()
                .expect("Write test shard");

            shard
                .get(&key)
                .expect("The entry was just inserted")
                .used
                .store(false, Ordering::Relaxed);
        }

        assert_eq!(get(shards, &key).as_deref(), Some(&7));

        let shard = shards.shards[shard_of(&key)]
            .read()
            .expect("Read test shard");

        assert!(
            shard
                .get(&key)
                .expect("Still there")
                .used
                .load(Ordering::Relaxed),
            "the hit should have set the entry's second-chance bit"
        );
    }

    /// Resizing moves an entry into its own key space, so a fresh shape can
    /// never be served a buffer that was produced by `set_size` + `align`.
    #[test]
    fn a_resized_key_is_not_a_shaped_key() {
        let shaped = key("content", 10.0);

        assert!(shaped != shaped.resized(Size::new(10.0, 100.0)));
    }
}

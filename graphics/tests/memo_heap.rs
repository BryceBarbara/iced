//! WGUI-D967: the paragraph memo's byte budget bounds the heap it really
//! retains, not just its own estimate of it.
//!
//! Its own test binary, holding one test, so nothing else allocates while
//! the heap is read. Linux + glibc only: it reads `mallinfo2`, which sums
//! every arena's in-use bytes (`uordblks`) and mmapped chunks (`hblkhd`).
#![cfg(all(target_os = "linux", target_env = "gnu"))]
#![allow(unsafe_code)]

use iced_graphics::core::alignment;
use iced_graphics::core::text::{
    Alignment, LineHeight, Paragraph as _, Shaping, Span, Text, Wrapping,
};
use iced_graphics::core::{Color, Font, Pixels, Size};
use iced_graphics::text::paragraph::{
    self, MEMO_BUDGET, memo_bytes, release_memo,
};

/// glibc's `struct mallinfo2`.
#[repr(C)]
struct MallInfo2 {
    arena: usize,
    ordblks: usize,
    smblks: usize,
    hblks: usize,
    hblkhd: usize,
    usmblks: usize,
    fsmblks: usize,
    uordblks: usize,
    fordblks: usize,
    keepcost: usize,
}

unsafe extern "C" {
    fn mallinfo2() -> MallInfo2;
}

/// The bytes in use on the heap now: allocated chunks plus mmapped ones.
fn in_use() -> usize {
    // SAFETY: `mallinfo2` takes no arguments and returns a plain struct.
    let info = unsafe { mallinfo2() };

    info.uordblks + info.hblkhd
}

fn text<T>(content: T, size: f32) -> Text<T> {
    Text {
        content,
        bounds: Size::new(900.0, 4000.0),
        size: Pixels(size),
        line_height: LineHeight::default(),
        font: Font::MONOSPACE,
        align_x: Alignment::Default,
        align_y: alignment::Vertical::Top,
        shaping: Shaping::Basic,
        wrapping: Wrapping::None,
    }
}

/// A hex-dump row: offset, sixteen bytes, their ASCII; distinct per `i`.
fn hex_row(i: usize) -> String {
    let bytes: Vec<u8> = (0..16)
        .map(|b| (i.wrapping_mul(31) + b * 7) as u8)
        .collect();
    let hex: Vec<String> = bytes.iter().map(|b| format!("{b:02x}")).collect();
    let ascii: String = bytes
        .iter()
        .map(|&b| if b.is_ascii_graphic() { b as char } else { '.' })
        .collect();

    format!("{:08x}  {}  |{ascii}|", i * 16, hex.join(" "))
}

/// Shapes `count` distinct paragraphs, dropping each, so only the memo keeps
/// them; returns the heap the memo held (in use before a release minus in
/// use after it) and the memo's own estimate of it.
fn held(count: usize, shape: impl Fn(usize)) -> (usize, usize) {
    let _ = release_memo();

    for i in 0..count {
        shape(i);
    }

    let estimate = memo_bytes();
    let before = in_use();
    let _ = release_memo();
    let after = in_use();

    (before.saturating_sub(after), estimate)
}

#[test]
fn the_memo_retains_no_more_heap_than_its_budget() {
    // Warm the font system's own caches (font data, matches) first, so the
    // measured stretch sees only what the memo keeps.
    for i in 0..64 {
        let _ = paragraph::Paragraph::with_text(text(&*hex_row(i), 14.0));
    }

    let plain = |i: usize| {
        let row = hex_row(i + 1_000_000);
        let _ = paragraph::Paragraph::with_text(text(row.as_str(), 14.0));
    };

    let rich = |i: usize| {
        let row = hex_row(i + 2_000_000);
        let words: Vec<&str> = row.split(' ').collect();
        let spans: Vec<Span<'_, ()>> = words
            .iter()
            .take(16)
            .enumerate()
            .map(|(n, word)| {
                Span::new(*word).color(Color::from_rgb8(
                    n as u8 * 13,
                    90,
                    (i % 251) as u8,
                ))
            })
            .collect();
        let _ = paragraph::Paragraph::with_spans(text(spans.as_slice(), 14.0));
    };

    for (name, shape) in [
        ("plain", &plain as &dyn Fn(usize)),
        ("rich", &rich as &dyn Fn(usize)),
    ] {
        // Under the budget (nothing evicted) and far past it (twelve
        // budgets' worth of distinct shapes, swept many times over).
        for count in [1000, 12_000] {
            let (heap, est) = held(count, shape);
            let ratio = heap as f64 / est.max(1) as f64;

            println!(
                "D967 {name} n={count} est={est} heap={heap} \
                 ratio={ratio:.2} budget={MEMO_BUDGET}"
            );

            // The estimate tracks what the memo really keeps: a weight that
            // drifts back to a lower bound lets the heap outgrow the budget.
            assert!(
                (0.8..=1.2).contains(&ratio),
                "{name} n={count}: the memo holds {heap} heap bytes but \
                 weighs them at {est} (ratio {ratio:.2})"
            );

            assert!(
                heap <= MEMO_BUDGET,
                "{name} n={count}: the memo holds {heap} heap bytes, over \
                 its {MEMO_BUDGET}-byte budget"
            );
        }
    }
}

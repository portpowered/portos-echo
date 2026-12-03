//! Size probe: links only the Japanese tables. Compare its stripped size with `size_base`.

use std::hint::black_box;
use std::io::Write;

use echo_ruby::{Annotator, Japanese};

fn main() -> std::io::Result<()> {
    let (_, segments) = Japanese.annotate(black_box("今日は家で寿司を食べます"));
    writeln!(std::io::stdout().lock(), "{}", segments.len())
}

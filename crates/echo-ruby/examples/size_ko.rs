//! Size probe: links only the Korean tables. Compare its stripped size with `size_base`.

use std::hint::black_box;
use std::io::Write;

use echo_ruby::{Annotator, Korean};

fn main() -> std::io::Result<()> {
    let (_, segments) = Korean.annotate(black_box("안녕하세요, 같이 갈까요?"));
    writeln!(std::io::stdout().lock(), "{}", segments.len())
}

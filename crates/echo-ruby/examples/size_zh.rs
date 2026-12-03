//! Size probe: links only the Chinese tables. Compare its stripped size with `size_base`.

use std::hint::black_box;
use std::io::Write;

use echo_ruby::{Annotator, Chinese};

fn main() -> std::io::Result<()> {
    let (_, segments) = Chinese.annotate(black_box("我要去银行，然后走路回家"));
    writeln!(std::io::stdout().lock(), "{}", segments.len())
}

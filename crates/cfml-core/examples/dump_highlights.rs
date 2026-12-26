//! Prints the CFML plugin's own highlight tokens and SQL/embedded injections for a file:
//! `cargo run -p cfml-core --example dump_highlights -- <file>`
use cfml_core::lexer::lex;
use cfml_core::syntax::{build_highlights, build_injections};

fn main() {
    let path = std::env::args().nth(1).expect("usage: dump_highlights <file>");
    let text = std::fs::read_to_string(&path).expect("read file");
    let lex_res = lex(&text, false);

    let mut line = 1u32;
    let mut line_start = 0usize;
    for h in build_highlights(&lex_res) {
        let b0 = h.range.start;
        let b1 = h.range.end;
        while line_start < b0 {
            if text.as_bytes()[line_start] == b'\n' {
                line += 1;
                line_start += 1;
            } else {
                line_start += 1;
            }
        }
        let shown: String = text[b0..b1].chars().take(60).collect();
        println!("{line:>4} {:<14} {}", format!("{:?}", h.category), shown.escape_debug());
    }
    eprintln!("--- embedded regions ({}) ---", lex_res.embedded_regions.len());
    for r in &lex_res.embedded_regions {
        let first = text[r.start..r.end].lines().next().unwrap_or_default();
        println!("{:>6}..{:<6} {:?} {}", r.start, r.end, r.language, first.escape_debug());
    }
    eprintln!("--- injections ---");
    for i in build_injections(&text, &lex_res) {
        let s = &text[i.start..i.end];
        let first = s.lines().next().unwrap_or_default();
        println!("{:>6}..{:<6} {:<8} {}", i.start, i.end, i.language, first.escape_debug());
    }
}

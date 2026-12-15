//! Deterministic synthetic inputs shared by tests and the benchmark binary.

/// Generates a Rust-like source file of `n` lines (no trailing newline in each
/// element; join with `\n` plus a final `\n`).
pub fn generate_rust_lines(n: usize) -> Vec<String> {
    let mut lines = Vec::with_capacity(n);
    for i in 0..n {
        let line = match i % 23 {
            0 => format!("pub fn function_{}(input: &[u32]) -> usize {{", i / 23),
            1 => "    let mut total: usize = 0;".to_string(),
            2 => "    // Accumulate values from the slice.".to_string(),
            3 => "    for (index, value) in input.iter().enumerate() {".to_string(),
            4 => format!("        if *value > {} {{", i % 11),
            5 => "            total += (*value as usize) + index;".to_string(),
            6 => "        } else {".to_string(),
            7 => "            total = total.saturating_sub(index % 3);".to_string(),
            8 => "        }".to_string(),
            9 => "    }".to_string(),
            10 => format!("    let label = \"block_{}\";", i / 23),
            11 => "    if total % 2 == 0 {".to_string(),
            12 => "        println!(\"{} -> {}\", label, total);".to_string(),
            13 => "    }".to_string(),
            14 => "    total".to_string(),
            15 => "}".to_string(),
            16 => String::new(),
            17 => format!("const LIMIT_{}: usize = {};", i, i * 3 + 1),
            18 => format!("type Alias_{} = Result<usize, String>;", i),
            19 => "/* block comment */".to_string(),
            20 => format!("static NAMES_{}: [&str; 2] = [\"alpha\", \"beta\"];", i),
            21 => format!("    let checked_{} = total.checked_add({});", i, i % 17),
            _ => "    // end of block".to_string(),
        };
        lines.push(line);
    }
    lines
}

fn next_rng(state: &mut u64) -> u64 {
    *state = state
        .wrapping_mul(6364136223846793005)
        .wrapping_add(1442695040888963407);
    *state
}

/// Returns a modified copy of `base` where roughly `percent`% of the lines
/// (scattered pseudo-randomly by `seed`) are edited. Each edit keeps much of
/// the line intact so inline diffing has realistic work to do.
pub fn apply_scattered_edits(base: &[String], percent: u32, seed: u64) -> Vec<String> {
    let mut rng = seed ^ 0x9E37_79B9_7F4A_7C15;
    let mut out = Vec::with_capacity(base.len());
    for line in base {
        let roll = (next_rng(&mut rng) >> 33) % 100;
        if (roll as u32) < percent && !line.is_empty() {
            out.push(mutate_line(line));
        } else {
            out.push(line.clone());
        }
    }
    out
}

fn mutate_line(line: &str) -> String {
    // Prefer changing a digit so the pair stays very similar.
    if let Some((idx, ch)) = line.char_indices().find(|(_, c)| c.is_ascii_digit()) {
        let replacement = if ch == '9' { '1' } else { ((ch as u8) + 1) as char };
        let mut s = String::with_capacity(line.len());
        s.push_str(&line[..idx]);
        s.push(replacement);
        s.push_str(&line[idx + ch.len_utf8()..]);
        return s;
    }
    if let Some(pos) = line.find("label") {
        format!("{}labels{}", &line[..pos], &line[pos + 5..])
    } else {
        format!("{line} // edited")
    }
}

/// Adds trailing whitespace to every non-empty line (used to show that
/// ignore-whitespace returns zero hunks where exact diff returns many).
pub fn add_trailing_spaces(lines: &[String]) -> Vec<String> {
    lines
        .iter()
        .map(|l| if l.is_empty() { l.clone() } else { format!("{l}   ") })
        .collect()
}

/// Joins lines into a file text with `\n`, adding a trailing newline.
pub fn join_lines(lines: &[String]) -> String {
    let mut s = String::new();
    for l in lines {
        s.push_str(l);
        s.push('\n');
    }
    s
}

/// Deterministic small test document for randomized git-parity tests.
pub fn random_doc(state: &mut u64, lines: usize) -> String {
    const VOCAB: &[&str] = &[
        "fn main() {",
        "    let a = 1;",
        "    let b = 2;",
        "    if a > b {",
        "        println!(\"a\");",
        "    }",
        "",
        "}",
        "// comment",
        "    total += value;",
    ];
    let mut s = String::new();
    for _ in 0..lines {
        let idx = (next_rng(state) >> 33) as usize % VOCAB.len();
        s.push_str(VOCAB[idx]);
        s.push('\n');
    }
    s
}

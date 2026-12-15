"""Generate deterministic ~5000-line Rust sources and a full-context unified patch."""
import pathlib
import subprocess

ROOT = pathlib.Path(__file__).resolve().parent.parent
ASSETS = ROOT / "assets"
ASSETS.mkdir(exist_ok=True)


def source(module_count: int, modified: bool) -> list[str]:
    lines: list[str] = []
    lines.append("//! Synthetic review workload: generated Rust modules for GPUI Kit validation.")
    lines.append("//! 中文注释：这里用于验证 CJK 字形渲染与语法高亮。")
    lines.append("")
    for m in range(module_count):
        name = f"Worker{m:03d}"
        lines.append(f"// ---- module {m:03d} ----")
        lines.append("use std::sync::{Arc, Mutex};")
        lines.append("")
        lines.append(f"/// A worker that processes batches for shard {m}.")
        lines.append("#[derive(Debug, Clone)]")
        lines.append(f"pub struct {name} {{")
        lines.append("    pub id: usize,")
        lines.append("    pub name: &'static str,")
        lines.append("    pub retries: u32,")
        lines.append("}")
        lines.append("")
        lines.append(f"impl {name} {{")
        lines.append("    pub fn new(id: usize, name: &'static str) -> Self {")
        lines.append("        Self { id, name, retries: 3 }")
        lines.append("    }")
        lines.append("")
        lines.append("    pub async fn run(&self, items: &[usize]) -> Result<usize, String> {")
        lines.append("        let mut total = 0usize;")
        if modified and m % 7 == 0:
            lines.append("        let shared = Arc::new(Mutex::new(Vec::<usize>::new()));")
            lines.append("        for item in items.iter().copied() {")
            lines.append("            total = total.wrapping_add(item); // async worker")
            lines.append("            shared.lock().unwrap().push(item);")
            lines.append("        }")
        else:
            lines.append("        for item in items.iter().copied() {")
            lines.append("            total = total.wrapping_add(item);")
            lines.append("        }")
        lines.append("        if total == 0 {")
        lines.append('            return Err(format!("empty batch for {}", self.name));')
        lines.append("        }")
        lines.append("        Ok(total)")
        lines.append("    }")
        lines.append("")
        if modified and m % 11 == 0:
            lines.append("    pub fn label(&self) -> String {")
            lines.append('        format!("{} #{}", self.name, self.id)')
            lines.append("    }")
            lines.append("")
        lines.append("    pub fn describe(&self) -> &'static str {")
        if modified and m % 3 == 0:
            lines.append('        "worker with retry and batching support"')
        else:
            lines.append('        "worker for shard processing"')
        lines.append("    }")
        lines.append("}")
        lines.append("")
    return lines


# Pick module count so original is close to 5000 lines.
base_count = len(source(1, False)) - 3
module_count = round((5000 - 3) / base_count)
v1 = source(module_count, False)
v2 = source(module_count, True)
(ASSETS / "original.rs").write_text("\n".join(v1) + "\n", encoding="utf-8", newline="\n")
(ASSETS / "modified.rs").write_text("\n".join(v2) + "\n", encoding="utf-8", newline="\n")
print(f"module_count={module_count} base_per_module={base_count}")
print(f"original lines: {len(v1) + 1}, modified lines: {len(v2) + 1}")

proc = subprocess.run(
    [
        "git",
        "diff",
        "--no-index",
        "--no-prefix",
        "--unified=100000",
        "original.rs",
        "modified.rs",
    ],
    cwd=ASSETS,
    capture_output=True,
)
assert proc.returncode == 1, proc.stderr.decode("utf-8", errors="replace")
patch = proc.stdout.decode("utf-8")
lines = patch.splitlines(keepends=True)
assert lines[0].startswith("diff --git "), lines[0]
lines[0] = "diff --git a/src/review/engine.rs b/src/review/engine.rs\n"
for i, line in enumerate(lines):
    if line.startswith("--- "):
        lines[i] = "--- a/src/review/engine.rs\n"
    elif line.startswith("+++ "):
        lines[i] = "+++ b/src/review/engine.rs\n"
        break
(ASSETS / "engine.diff").write_text("".join(lines), encoding="utf-8", newline="\n")
print(f"patch lines: {len(lines)}, bytes: {len(''.join(lines).encode('utf-8'))}")

//! 第 3b 轮修复回归测试：RS-1/RC-05（Hunk 合成 EOL）、RS-3（Undo 崩溃恢复）、
//! RS-12（Prepared 恢复不触碰外部修改）、RQ-15（journal / 备份回收）。
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::too_many_lines,
    clippy::permissions_set_readonly_false
)]

use std::fs;
use std::path::{Path, PathBuf};

use rw_apply::{
    ApplyError, ApplyPlan, ApplyRecord, ExpectedState, FileChange, JournalState, LineEdit,
    ReclaimOutcome, RecoveryOutcome, UNDO_MARKER_FILE_NAME, compose_partial, execute, load_record,
    reclaim_journal, reclaim_orphan_journal_dir, recover_incomplete, sha256_hex, undo,
};
use rw_diff_engine::text::TextDocument;

fn setup() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let tmp = tempfile::tempdir().expect("tempdir");
    let ws = tmp.path().join("workspace");
    let journal = tmp.path().join("journal");
    fs::create_dir_all(&ws).expect("create workspace");
    (tmp, ws, journal)
}

fn sha(bytes: &[u8]) -> ExpectedState {
    ExpectedState::Sha256(sha256_hex(bytes))
}

fn read(path: &Path) -> Vec<u8> {
    fs::read(path).expect("read file")
}

fn marker_path(journal: &Path) -> PathBuf {
    journal.join(UNDO_MARKER_FILE_NAME)
}

fn write_marker(journal: &Path, record: &ApplyRecord) {
    fs::write(
        marker_path(journal),
        format!("{{\"id\":\"{}\"}}", record.id),
    )
    .expect("write undo marker");
}

fn restore_temp_name(record_id: &str, index: usize) -> String {
    let digest = sha256_hex(record_id.as_bytes());
    format!(".rwb-restore-{}-{index}", &digest[..16])
}

fn restore_from_backup(journal: &Path, ws: &Path, record: &ApplyRecord, index: usize) {
    let backup = journal.join(
        record.files[index]
            .backup_path
            .as_deref()
            .expect("backup path"),
    );
    let target = ws.join(&record.files[index].rel_path);
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent).expect("create parent");
    }
    fs::write(target, read(&backup)).expect("restore backup");
}

fn mutate_journal(journal: &Path, mutate: impl FnOnce(&mut serde_json::Value)) {
    let path = journal.join(rw_apply::JOURNAL_FILE_NAME);
    let mut value: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&path).expect("read journal")).expect("parse");
    mutate(&mut value);
    fs::write(
        &path,
        serde_json::to_vec_pretty(&value).expect("serialize journal"),
    )
    .expect("write journal");
}

/// 参考模型：独立按「未修改行保留原始 EOL、新增行使用主导 EOL、末行按意图/基准状态」
/// 计算期望文本（仅 UTF-8 测试输入）。
fn reference_text(base: &TextDocument, edits: &[LineEdit]) -> String {
    let dominant = base.eol().dominant();
    let mut entries: Vec<(String, String, bool, Option<bool>)> = Vec::new();
    let mut cursor = 0usize;
    for edit in edits {
        while cursor < edit.old_start {
            entries.push((
                base.line(cursor).unwrap_or_default().to_owned(),
                base.line_eol(cursor).unwrap_or_default().to_owned(),
                false,
                None,
            ));
            cursor += 1;
        }
        for line in &edit.new_lines {
            entries.push((
                line.clone(),
                dominant.to_owned(),
                true,
                edit.trailing_newline,
            ));
        }
        cursor += edit.old_len;
    }
    while cursor < base.line_count() {
        entries.push((
            base.line(cursor).unwrap_or_default().to_owned(),
            base.line_eol(cursor).unwrap_or_default().to_owned(),
            false,
            None,
        ));
        cursor += 1;
    }
    let mut text = String::new();
    let last_index = entries.len().saturating_sub(1);
    for (index, (content, eol, inserted, trailing)) in entries.into_iter().enumerate() {
        let final_eol = if index < last_index {
            if eol.is_empty() {
                dominant.to_owned()
            } else {
                eol
            }
        } else if inserted {
            if trailing.unwrap_or(base.eol().trailing_newline) {
                if eol.is_empty() {
                    dominant.to_owned()
                } else {
                    eol
                }
            } else {
                String::new()
            }
        } else {
            eol
        };
        text.push_str(&content);
        text.push_str(&final_eol);
    }
    text
}

/// RS-1 / RC-05：覆盖 CRLF / LF / CR / 混合 / 无末尾换行 / 空基准与各种编辑位置。
#[test]
fn rs_1_compose_partial_eol_property_matrix() {
    let bases = [
        "",
        "\n",
        "\r\n",
        "a",
        "a\n",
        "a\r\n",
        "a\r",
        "a\nb",
        "a\r\nb",
        "a\rb",
        "a\r\nb\nc",
        "a\nb\r\nc\rd",
        "a\r\nb\r\nc\r\n",
        "a\n\nb",
        "x\ry\rz",
        "not-bom-literal",
    ];
    for text in bases {
        let base = TextDocument::from_text(text);
        let n = base.line_count();
        let mut cases: Vec<Vec<LineEdit>> = vec![
            vec![LineEdit::new(0, 0, vec!["ins".to_owned()])],
            vec![LineEdit::new(0, 0, vec!["i1".to_owned(), "i2".to_owned()])],
            vec![LineEdit::new(n, 0, vec!["tail".to_owned()])],
            vec![LineEdit::new(n, 0, vec!["tail".to_owned()]).with_trailing_newline(true)],
            vec![LineEdit::new(n, 0, vec!["tail".to_owned()]).with_trailing_newline(false)],
        ];
        if n > 0 {
            let delete_last = LineEdit::new(n - 1, 1, Vec::new());
            let replace_last = LineEdit::new(n - 1, 1, vec!["rep".to_owned()]);
            cases.push(vec![delete_last.clone()]);
            cases.push(vec![replace_last.clone()]);
            cases.push(vec![replace_last.clone().with_trailing_newline(true)]);
            cases.push(vec![replace_last.clone().with_trailing_newline(false)]);
        }
        if n > 1 {
            cases.push(vec![
                LineEdit::new(0, 1, vec!["first".to_owned()]),
                LineEdit::new(n - 1, 1, Vec::new()),
            ]);
            cases.push(vec![LineEdit::new(1, n - 1, Vec::new())]);
            cases.push(vec![
                LineEdit::new(0, 1, vec!["A".to_owned(), "B".to_owned()]),
                LineEdit::new(n, 0, vec!["C".to_owned()]),
            ]);
        }
        cases.push(vec![
            LineEdit::new(0, n, Vec::new()),
            LineEdit::new(n, 0, vec!["only".to_owned()]),
        ]);
        for edits in cases {
            let out = compose_partial(&base, &edits).expect("compose");
            let expected = reference_text(&base, &edits);
            assert_eq!(
                String::from_utf8(out.clone()).unwrap(),
                expected,
                "base {text:?} edits {edits:?}"
            );
            let decoded = TextDocument::from_bytes(&out).expect("decode output");
            assert_eq!(decoded.byte_len(), out.len());
        }
        // 空编辑逐字节返回基准。
        assert_eq!(
            compose_partial(&base, &[]).expect("identity"),
            base.encode().unwrap()
        );
    }
}

/// RS-1 / RC-05：确定性伪随机编辑（LCG）矩阵，覆盖多编辑与混合 EOL。
#[test]
fn rs_1_compose_partial_eol_generated_cases() {
    let mut state = 0x1234_5678_9abc_def0u64;
    let mut next = || {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (state >> 33) as usize
    };
    let eols = ["\n", "\r\n", "\r"];
    for case in 0..80 {
        let line_count = next() % 6;
        let mut text = String::new();
        let trailing = next() % 2 == 0;
        for line in 0..line_count {
            text.push_str(&format!("L{case}x{line}"));
            if line + 1 < line_count || trailing {
                text.push_str(eols[next() % 3]);
            }
        }
        let base = TextDocument::from_text(&text);
        let mut edits = Vec::new();
        let mut cursor = 0usize;
        while cursor <= base.line_count() {
            let remaining = base.line_count() - cursor;
            if remaining == 0 {
                if next() % 3 == 0 {
                    let mut edit = LineEdit::new(cursor, 0, vec![format!("ins{case}")]);
                    if next() % 2 == 0 {
                        edit = edit.with_trailing_newline(next() % 2 == 0);
                    }
                    edits.push(edit);
                }
                break;
            }
            let skip = next() % (remaining + 1);
            cursor += skip;
            if cursor > base.line_count() {
                break;
            }
            let len = next() % (base.line_count() - cursor + 1);
            let new_count = next() % 3;
            let new_lines: Vec<String> = (0..new_count)
                .map(|j| format!("new{case}-{cursor}-{j}"))
                .collect();
            let mut edit = LineEdit::new(cursor, len, new_lines);
            if next() % 3 == 0 {
                edit = edit.with_trailing_newline(next() % 2 == 0);
            }
            edits.push(edit);
            cursor += len;
            if len == 0 && new_count == 0 {
                break;
            }
        }
        let out = compose_partial(&base, &edits).expect("compose generated");
        let expected = reference_text(&base, &edits);
        assert_eq!(
            String::from_utf8(out).unwrap(),
            expected,
            "case {case} base {text:?} edits {edits:?}"
        );
    }
}

/// RS-1 / RC-05：直接复现缺陷中的三个端到端行编辑场景。
#[test]
fn rs_1_rc_05_reported_compose_repros() {
    let base = TextDocument::from_text("line1\r\nline2");
    assert_eq!(
        compose_partial(&base, &[LineEdit::new(1, 1, Vec::new())]).unwrap(),
        b"line1\r\n"
    );
    let base = TextDocument::from_text("line1\nline2");
    assert_eq!(
        compose_partial(&base, &[LineEdit::new(1, 1, Vec::new())]).unwrap(),
        b"line1\n"
    );
    let base = TextDocument::from_text("");
    assert_eq!(
        compose_partial(&base, &[LineEdit::new(0, 0, vec!["hello".to_owned()])]).unwrap(),
        b"hello"
    );
    let base = TextDocument::from_text("line1");
    assert_eq!(
        compose_partial(
            &base,
            &[LineEdit::new(0, 1, vec!["line1".to_owned()]).with_trailing_newline(true)]
        )
        .unwrap(),
        b"line1\n"
    );
    // 旧序列化数据缺少 trailing_newline 字段时默认为 None。
    let parsed: LineEdit =
        serde_json::from_str(r#"{"old_start":0,"old_len":0,"new_lines":["x"]}"#).unwrap();
    assert_eq!(parsed.trailing_newline, None);
}

/// RS-3：Undo 写入标记后（甚至已恢复部分文件）崩溃，启动恢复幂等补完 Undo。
#[test]
fn rs_3_recovery_finishes_interrupted_undo() {
    let (_tmp, ws, journal) = setup();
    for (name, content) in [("a.txt", "a0"), ("b.txt", "b0"), ("c.txt", "c0")] {
        fs::write(ws.join(name), content).unwrap();
    }
    let plan = ApplyPlan::new(
        &ws,
        vec![
            FileChange::write("a.txt", sha(b"a0"), b"a1".to_vec()),
            FileChange::write("b.txt", sha(b"b0"), b"b1".to_vec()),
            FileChange::write("c.txt", sha(b"c0"), b"c1".to_vec()),
        ],
    );
    let record = execute(&plan, &journal).unwrap();
    // 模拟：写入 Undo 标记后崩溃，且已恢复最后一个文件（逆序恢复第一步）。
    write_marker(&journal, &record);
    restore_from_backup(&journal, &ws, &record, 2);
    // 崩溃残留的确定性恢复临时文件也应被清理。
    let temp = ws.join(restore_temp_name(&record.id, 1));
    fs::write(&temp, b"partial restore temp").unwrap();

    let outcome = recover_incomplete(&journal).unwrap();
    match outcome {
        RecoveryOutcome::Finished { record: recovered } => {
            assert_eq!(recovered.id, record.id);
            assert_eq!(recovered.state, JournalState::Undone);
        }
        other => panic!("expected Finished(Undone), got {other:?}"),
    }
    assert_eq!(read(&ws.join("a.txt")), b"a0");
    assert_eq!(read(&ws.join("b.txt")), b"b0");
    assert_eq!(read(&ws.join("c.txt")), b"c0");
    assert!(!temp.exists(), "restore temp cleaned by recovery");
    assert!(!marker_path(&journal).exists(), "undo marker removed");
    assert_eq!(
        load_record(&journal).unwrap().unwrap().state,
        JournalState::Undone
    );
    assert_eq!(
        recover_incomplete(&journal).unwrap(),
        RecoveryOutcome::AlreadyComplete {
            id: record.id,
            state: JournalState::Undone,
        }
    );
}

/// RS-3：只写标记、尚未恢复任何文件时崩溃；恢复同样补完 Undo，并处理新建文件。
#[test]
fn rs_3_recovery_finishes_undo_from_marker_only_with_created_and_deleted_files() {
    let (_tmp, ws, journal) = setup();
    fs::write(ws.join("a.txt"), b"a0").unwrap();
    fs::write(ws.join("del.txt"), b"d0").unwrap();
    let plan = ApplyPlan::new(
        &ws,
        vec![
            FileChange::write("a.txt", sha(b"a0"), b"a1".to_vec()),
            FileChange::write("added.txt", ExpectedState::Absent, b"new".to_vec()),
            FileChange::delete("del.txt", sha(b"d0")),
        ],
    );
    let record = execute(&plan, &journal).unwrap();
    write_marker(&journal, &record);
    let outcome = recover_incomplete(&journal).unwrap();
    assert!(matches!(outcome, RecoveryOutcome::Finished { .. }));
    assert_eq!(read(&ws.join("a.txt")), b"a0");
    assert_eq!(read(&ws.join("del.txt")), b"d0");
    assert!(!ws.join("added.txt").exists());
    assert!(!marker_path(&journal).exists());
}

/// RS-3：对部分恢复 / 已写标记的 Undo 直接重试 `undo` 必须补完而不是拒绝。
#[test]
fn rs_3_undo_retries_partial_restore_and_legacy_mixed_state() {
    let (_tmp, ws, journal) = setup();
    for (name, content) in [("a.txt", "a0"), ("b.txt", "b0"), ("c.txt", "c0")] {
        fs::write(ws.join(name), content).unwrap();
    }
    let plan = ApplyPlan::new(
        &ws,
        vec![
            FileChange::write("a.txt", sha(b"a0"), b"a1".to_vec()),
            FileChange::write("b.txt", sha(b"b0"), b"b1".to_vec()),
            FileChange::write("c.txt", sha(b"c0"), b"c1".to_vec()),
        ],
    );

    // 1) 有标记且已恢复一个文件：重试 undo 补完。
    let journal1 = journal.with_file_name("journal1");
    let record1 = execute(&plan, &journal1).unwrap();
    write_marker(&journal1, &record1);
    restore_from_backup(&journal1, &ws, &record1, 2);
    let report = undo(&record1, &journal1).expect("resume undo with marker");
    assert_eq!(report.state, JournalState::Undone);
    for (name, content) in [("a.txt", b"a0"), ("b.txt", b"b0"), ("c.txt", b"c0")] {
        assert_eq!(read(&ws.join(name)), content);
    }
    assert!(!marker_path(&journal1).exists());

    // 2) 无标记但工作区处于部分 Undo 状态（旧版 / 手工模拟崩溃）：重试 undo 仍可安全补完
    //    已恢复文件跳过、其余从备份恢复。
    fs::write(ws.join("a.txt"), b"a0").unwrap();
    fs::write(ws.join("b.txt"), b"b0").unwrap();
    fs::write(ws.join("c.txt"), b"c0").unwrap();
    let journal2 = journal.with_file_name("journal2");
    let record2 = execute(&plan, &journal2).unwrap();
    restore_from_backup(&journal2, &ws, &record2, 2);
    let report = undo(&record2, &journal2).expect("resume legacy partial undo");
    assert_eq!(report.state, JournalState::Undone);
    assert_eq!(read(&ws.join("a.txt")), b"a0");
    assert_eq!(read(&ws.join("b.txt")), b"b0");
    assert_eq!(read(&ws.join("c.txt")), b"c0");

    // 3) 同一状态走启动恢复：也识别为被中断的 Undo 并补完。
    fs::write(ws.join("a.txt"), b"a0").unwrap();
    fs::write(ws.join("b.txt"), b"b0").unwrap();
    fs::write(ws.join("c.txt"), b"c0").unwrap();
    let journal3 = journal.with_file_name("journal3");
    let record3 = execute(&plan, &journal3).unwrap();
    restore_from_backup(&journal3, &ws, &record3, 2);
    let outcome = recover_incomplete(&journal3).unwrap();
    match outcome {
        RecoveryOutcome::Finished { record } => assert_eq!(record.state, JournalState::Undone),
        other => panic!("expected Finished(Undone), got {other:?}"),
    }
    assert_eq!(read(&ws.join("a.txt")), b"a0");
    assert_eq!(read(&ws.join("b.txt")), b"b0");
    assert_eq!(read(&ws.join("c.txt")), b"c0");
}

/// RS-3：Undo 冲突（外部内容既非 before 也非 after）仍整体拒绝且不写 Undo 标记。
#[test]
fn rs_3_undo_conflict_does_not_modify_or_mark() {
    let (_tmp, ws, journal) = setup();
    for (name, content) in [("a.txt", "a0"), ("b.txt", "b0"), ("c.txt", "c0")] {
        fs::write(ws.join(name), content).unwrap();
    }
    let plan = ApplyPlan::new(
        &ws,
        vec![
            FileChange::write("a.txt", sha(b"a0"), b"a1".to_vec()),
            FileChange::write("b.txt", sha(b"b0"), b"b1".to_vec()),
            FileChange::write("c.txt", sha(b"c0"), b"c1".to_vec()),
        ],
    );
    let record = execute(&plan, &journal).unwrap();
    restore_from_backup(&journal, &ws, &record, 2); // c 已恢复（before）
    fs::write(ws.join("a.txt"), b"EXTERNAL").unwrap(); // a 两者都不是
    let err = undo(&record, &journal).expect_err("must refuse external edit");
    match err {
        ApplyError::UndoConflict { files } => assert_eq!(files, vec!["a.txt".to_owned()]),
        other => panic!("expected UndoConflict, got {other:?}"),
    }
    assert!(
        !marker_path(&journal).exists(),
        "conflict must not write marker"
    );
    assert_eq!(read(&ws.join("a.txt")), b"EXTERNAL");
    assert_eq!(read(&ws.join("b.txt")), b"b1");
    assert_eq!(read(&ws.join("c.txt")), b"c0");
    assert_eq!(
        load_record(&journal).unwrap().unwrap().state,
        JournalState::Committed
    );
}

/// RS-12：Prepared journal 的目标被外部编辑时，恢复只清理暂存临时文件与新建目录并
/// 置 RolledBack，不触碰外部内容，也不永久卡在 Prepared。
#[test]
fn rs_12_prepared_recovery_cleans_without_touching_externally_edited_target() {
    let (_tmp, ws, journal) = setup();
    fs::write(ws.join("f1.txt"), b"one").unwrap();
    fs::write(ws.join("f2.txt"), b"two").unwrap();
    let plan = ApplyPlan::new(
        &ws,
        vec![
            FileChange::write("f1.txt", sha(b"one"), b"ONE".to_vec()),
            FileChange::write("f2.txt", sha(b"two"), b"TWO".to_vec()),
        ],
    );
    let record = execute(&plan, &journal).unwrap();
    mutate_journal(&journal, |value| {
        value["state"] = serde_json::json!("prepared");
        value["files"][0]["done"] = serde_json::json!(false);
        value["files"][1]["done"] = serde_json::json!(false);
    });
    // 还原目标到 before，重新造出暂存临时文件，再把 f1 外部改成 before/after 之外。
    fs::write(ws.join("f1.txt"), b"one").unwrap();
    fs::write(ws.join("f2.txt"), b"two").unwrap();
    let mut temps = Vec::new();
    for file in &record.files {
        let temp = ws.join(file.temp_name.as_deref().unwrap());
        fs::write(&temp, b"stale temp").unwrap();
        temps.push(temp);
    }
    fs::write(ws.join("f1.txt"), b"USER-NEW-EDIT").unwrap();

    let outcome = recover_incomplete(&journal).unwrap();
    assert_eq!(
        outcome,
        RecoveryOutcome::RolledBack {
            id: record.id.clone()
        }
    );
    assert!(temps.iter().all(|temp| !temp.exists()), "temps cleaned");
    assert_eq!(read(&ws.join("f1.txt")), b"USER-NEW-EDIT");
    assert_eq!(read(&ws.join("f2.txt")), b"two");
    assert_eq!(
        load_record(&journal).unwrap().unwrap().state,
        JournalState::RolledBack
    );
    assert_eq!(
        recover_incomplete(&journal).unwrap(),
        RecoveryOutcome::AlreadyComplete {
            id: record.id,
            state: JournalState::RolledBack,
        }
    );
}

/// RS-12（新建目录场景）：Prepared 恢复清理新建空目录与其中的暂存文件。
#[test]
fn rs_12_prepared_recovery_removes_created_dirs_and_temps() {
    let (_tmp, ws, journal) = setup();
    let plan = ApplyPlan::new(
        &ws,
        vec![FileChange::write(
            "newdir/f.txt",
            ExpectedState::Absent,
            b"content".to_vec(),
        )],
    );
    let record = execute(&plan, &journal).unwrap();
    assert!(ws.join("newdir/f.txt").is_file());
    mutate_journal(&journal, |value| {
        value["state"] = serde_json::json!("prepared");
    });
    // 模拟未提交：删除目标、恢复暂存临时文件。
    fs::remove_file(ws.join("newdir/f.txt")).unwrap();
    let temp = ws
        .join("newdir")
        .join(record.files[0].temp_name.as_deref().unwrap());
    fs::write(&temp, b"staged").unwrap();
    let outcome = recover_incomplete(&journal).unwrap();
    assert_eq!(outcome, RecoveryOutcome::RolledBack { id: record.id });
    assert!(!temp.exists());
    assert!(!ws.join("newdir").exists(), "created dir cleaned");
}

/// RQ-15：终态（Committed / RolledBack / Undone）journal 与备份可由调用方回收；
/// 非终态拒绝回收；无 journal 的残留目录由专用 API 清理。
#[test]
fn rq_15_reclaim_terminal_journals_and_orphans() {
    let (_tmp, ws, journal) = setup();
    fs::write(ws.join("a.txt"), b"a0").unwrap();
    let plan = ApplyPlan::new(
        &ws,
        vec![FileChange::write("a.txt", sha(b"a0"), b"a1".to_vec())],
    );

    // Committed：调用方决定何时放弃 Undo；回收会删除 journal 与 backups。
    let record1 = execute(&plan, &journal).unwrap();
    assert!(journal.join("backups").exists());
    assert!(journal.join(rw_apply::JOURNAL_FILE_NAME).is_file());
    assert_eq!(
        reclaim_journal(&journal).unwrap(),
        ReclaimOutcome::Reclaimed {
            id: record1.id.clone(),
            state: JournalState::Committed,
        }
    );
    assert!(!journal.exists(), "journal + backups directory removed");

    // Undone：undo 不自动删除（保留策略由调用方决定），显式回收删除整个目录。
    fs::write(ws.join("a.txt"), b"a0").unwrap();
    let journal2 = journal.with_file_name("journal2");
    let record2 = execute(&plan, &journal2).unwrap();
    undo(&record2, &journal2).unwrap();
    assert!(journal2.join(rw_apply::JOURNAL_FILE_NAME).is_file());
    assert_eq!(
        reclaim_journal(&journal2).unwrap(),
        ReclaimOutcome::Reclaimed {
            id: record2.id.clone(),
            state: JournalState::Undone,
        }
    );
    assert!(!journal2.exists());

    // RolledBack：可回收。
    fs::write(ws.join("a.txt"), b"a0").unwrap();
    let journal3 = journal.with_file_name("journal3");
    let record3 = execute(&plan, &journal3).unwrap();
    mutate_journal(&journal3, |value| {
        value["state"] = serde_json::json!("rolled_back");
    });
    assert_eq!(
        reclaim_journal(&journal3).unwrap(),
        ReclaimOutcome::Reclaimed {
            id: record3.id,
            state: JournalState::RolledBack,
        }
    );
    assert!(!journal3.exists());

    // 非终态拒绝回收，目录保持原样；恢复/完成后可回收。
    fs::write(ws.join("a.txt"), b"a0").unwrap();
    let journal4 = journal.with_file_name("journal4");
    let record4 = execute(&plan, &journal4).unwrap();
    for state in ["prepared", "committing"] {
        mutate_journal(&journal4, |value| {
            value["state"] = serde_json::json!(state);
        });
        let err = reclaim_journal(&journal4).expect_err("non-terminal must be refused");
        assert!(matches!(err, ApplyError::InvalidState(_)), "got {err:?}");
        assert!(journal4.join(rw_apply::JOURNAL_FILE_NAME).is_file());
    }
    mutate_journal(&journal4, |value| {
        value["state"] = serde_json::json!("committed");
    });
    assert_eq!(
        reclaim_journal(&journal4).unwrap(),
        ReclaimOutcome::Reclaimed {
            id: record4.id,
            state: JournalState::Committed,
        }
    );

    // 无 journal 目录：reclaim_journal 返回 NoJournal 不删除；orphan API 清理残留。
    let empty_dir = journal.with_file_name("empty-dir");
    fs::create_dir_all(&empty_dir).unwrap();
    assert_eq!(
        reclaim_journal(&empty_dir).unwrap(),
        ReclaimOutcome::NoJournal
    );
    assert!(empty_dir.exists());
    assert!(reclaim_orphan_journal_dir(&empty_dir).unwrap());
    assert!(!empty_dir.exists());
    let orphan = journal.with_file_name("orphan-dir");
    fs::create_dir_all(orphan.join("backups")).unwrap();
    fs::write(orphan.join("backups/0.bin"), b"x").unwrap();
    assert!(reclaim_orphan_journal_dir(&orphan).unwrap());
    assert!(!orphan.exists());
    assert!(!reclaim_orphan_journal_dir(&orphan).unwrap());
    // 存在 journal 的目录不被 orphan API 删除。
    fs::write(ws.join("a.txt"), b"a0").unwrap();
    let journal5 = journal.with_file_name("journal5");
    execute(&plan, &journal5).unwrap();
    assert!(!reclaim_orphan_journal_dir(&journal5).unwrap());
    assert!(journal5.join(rw_apply::JOURNAL_FILE_NAME).is_file());
}

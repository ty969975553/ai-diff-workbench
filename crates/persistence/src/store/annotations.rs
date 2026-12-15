//! Annotation 聚合仓储：批注主行（锚点列 + 完整 JSON），以及回复、AI 评估历史、
//! 人工决策、修改记录与审计事件的关系投影表。

use rusqlite::types::Value;
use rusqlite::{OptionalExtension, Transaction, params, params_from_iter};
use rw_core::{
    AiAssessment, AnchorSide, Annotation, AnnotationId, AssessmentVerdict, HumanDecision,
    ModificationRecord, Reply, SessionId, Timestamp, VersionId,
};

use super::Store;
use super::util::{
    actor_json, clear_audit_rows, decode, encode, ensure_updated, insert_audit_rows, millis,
};
use crate::error::{PersistenceError, Result};

impl Store {
    /// 写入批注及其全部子表投影（单事务）。
    pub fn insert_annotation(&self, annotation: &Annotation) -> Result<()> {
        let mut conn = self.lock()?;
        let tx = conn.transaction()?;
        insert_annotation_row(&tx, annotation)?;
        write_children(&tx, annotation)?;
        tx.commit()?;
        Ok(())
    }

    /// 更新已存在的批注并重写子表投影（单事务）；不存在时返回 [`PersistenceError::NotFound`]。
    pub fn update_annotation(&self, annotation: &Annotation) -> Result<()> {
        let mut conn = self.lock()?;
        let tx = conn.transaction()?;
        let changed = tx.execute(
            "UPDATE annotations SET
                 session_id = ?1, version_id = ?2, target_type = ?3, file_path = ?4,
                 anchor_side = ?5, anchor_start_line = ?6, anchor_end_line = ?7, anchor_json = ?8,
                 body = ?9, author_json = ?10, created_at_ms = ?11, edited_at_ms = ?12,
                 status = ?13, stale = ?14, implementation_status = ?15, annotation_json = ?16
             WHERE id = ?17",
            params_from_iter(update_params(annotation)?),
        )?;
        ensure_updated(changed, "annotation", &annotation.id())?;
        clear_children(&tx, annotation.id())?;
        write_children(&tx, annotation)?;
        tx.commit()?;
        Ok(())
    }

    /// 按标识读取批注。
    pub fn annotation(&self, id: AnnotationId) -> Result<Option<Annotation>> {
        let conn = self.lock()?;
        let json: Option<String> = conn
            .query_row(
                "SELECT annotation_json FROM annotations WHERE id = ?1",
                params![id.to_string()],
                |row| row.get(0),
            )
            .optional()?;
        json.map(|text| decode(&text)).transpose()
    }

    /// 删除一条批注及其子表投影（回复、评估、决策、修改记录）；返回是否删除了行。
    ///
    /// 审计事件投影不随批注删除（保留会话级审计痕迹）；领域状态机不定义“已删除”状态，
    /// 调用方（服务层）负责在人工操作下调用。
    pub fn delete_annotation(&self, id: AnnotationId) -> Result<bool> {
        let conn = self.lock()?;
        let changed = conn.execute(
            "DELETE FROM annotations WHERE id = ?1",
            params![id.to_string()],
        )?;
        Ok(changed > 0)
    }

    /// 列出会话内全部批注（按创建时间与 ID 排序）。
    pub fn list_annotations_by_session(&self, session_id: SessionId) -> Result<Vec<Annotation>> {
        self.query_annotations(
            "SELECT annotation_json FROM annotations WHERE session_id = ?1 ORDER BY created_at_ms, id",
            session_id.to_string(),
        )
    }

    /// 列出指定版本的全部批注（按创建时间与 ID 排序）。
    pub fn list_annotations_by_version(&self, version_id: VersionId) -> Result<Vec<Annotation>> {
        self.query_annotations(
            "SELECT annotation_json FROM annotations WHERE version_id = ?1 ORDER BY created_at_ms, id",
            version_id.to_string(),
        )
    }

    /// 读取批注的回复投影表。
    pub fn list_replies(&self, annotation_id: AnnotationId) -> Result<Vec<Reply>> {
        let conn = self.lock()?;
        let mut statement = conn.prepare(
            "SELECT author_json, body, created_at_ms FROM replies WHERE annotation_id = ?1 ORDER BY seq",
        )?;
        let rows = statement.query_map(params![annotation_id.to_string()], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
            ))
        })?;
        let mut replies = Vec::new();
        for row in rows {
            let (author, body, at) = row?;
            replies.push(Reply {
                author: decode(&author)?,
                body,
                created_at: Timestamp::from_unix_millis(at),
            });
        }
        Ok(replies)
    }

    /// 读取批注的 AI 评估历史投影表（按追加顺序）。
    pub fn list_assessments(&self, annotation_id: AnnotationId) -> Result<Vec<AiAssessment>> {
        let conn = self.lock()?;
        let mut statement = conn.prepare(
            "SELECT verdict, confidence, intent, reasoning_summary, evidence_json, risks_json,
                    alternative, questions_json, requires_human_decision, assessed_at_ms, assessor_json
             FROM ai_assessments WHERE annotation_id = ?1 ORDER BY seq",
        )?;
        let rows = statement.query_map(params![annotation_id.to_string()], |row| {
            Ok(RawAssessment {
                verdict: row.get(0)?,
                confidence: row.get(1)?,
                intent: row.get(2)?,
                reasoning_summary: row.get(3)?,
                evidence_json: row.get(4)?,
                risks_json: row.get(5)?,
                alternative: row.get(6)?,
                questions_json: row.get(7)?,
                requires_human_decision: row.get(8)?,
                assessed_at_ms: row.get(9)?,
                assessor_json: row.get(10)?,
            })
        })?;
        let mut assessments = Vec::new();
        for row in rows {
            assessments.push(row?.into_assessment()?);
        }
        Ok(assessments)
    }

    /// 读取批注当前人工决策投影（没有时为 `None`）。
    pub fn human_decision(&self, annotation_id: AnnotationId) -> Result<Option<HumanDecision>> {
        let conn = self.lock()?;
        let row = conn
            .query_row(
                "SELECT decision_json, decided_by_json, decided_at_ms, note, assessment_index
                 FROM human_decisions WHERE annotation_id = ?1",
                params![annotation_id.to_string()],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, i64>(2)?,
                        row.get::<_, Option<String>>(3)?,
                        row.get::<_, Option<i64>>(4)?,
                    ))
                },
            )
            .optional()?;
        match row {
            None => Ok(None),
            Some((kind, by, at, note, index)) => Ok(Some(HumanDecision {
                kind: decode(&kind)?,
                decided_by: decode(&by)?,
                decided_at: Timestamp::from_unix_millis(at),
                note,
                assessment_index: index.and_then(|value| usize::try_from(value).ok()),
            })),
        }
    }

    /// 读取批注的修改记录投影表（按追加顺序）。
    pub fn list_implementation_records(
        &self,
        annotation_id: AnnotationId,
    ) -> Result<Vec<ModificationRecord>> {
        let conn = self.lock()?;
        let mut statement = conn.prepare(
            "SELECT at_ms, actor_json, version_id, summary, files_json
             FROM implementation_records WHERE annotation_id = ?1 ORDER BY seq",
        )?;
        let rows = statement.query_map(params![annotation_id.to_string()], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
            ))
        })?;
        let mut records = Vec::new();
        for row in rows {
            let (at, actor, version_id, summary, files) = row?;
            let version_id = match version_id {
                Some(text) => Some(text.parse::<VersionId>()?),
                None => None,
            };
            records.push(ModificationRecord {
                at: Timestamp::from_unix_millis(at),
                actor: decode(&actor)?,
                version_id,
                summary,
                files: decode(&files)?,
            });
        }
        Ok(records)
    }

    /// 按 SQL 模板读取批注 JSON 列表。
    fn query_annotations(&self, sql: &str, key: String) -> Result<Vec<Annotation>> {
        let conn = self.lock()?;
        let mut statement = conn.prepare(sql)?;
        let rows = statement.query_map(params![key], |row| row.get::<_, String>(0))?;
        let mut annotations = Vec::new();
        for row in rows {
            annotations.push(decode(&row?)?);
        }
        Ok(annotations)
    }
}

struct RawAssessment {
    verdict: String,
    confidence: f64,
    intent: String,
    reasoning_summary: String,
    evidence_json: String,
    risks_json: String,
    alternative: Option<String>,
    questions_json: String,
    requires_human_decision: bool,
    assessed_at_ms: i64,
    assessor_json: String,
}

impl RawAssessment {
    fn into_assessment(self) -> Result<AiAssessment> {
        let verdict = match self.verdict.as_str() {
            "accepted" => AssessmentVerdict::Accepted,
            "partially_accepted" => AssessmentVerdict::PartiallyAccepted,
            "rejected" => AssessmentVerdict::Rejected,
            "need_clarification" => AssessmentVerdict::NeedClarification,
            other => {
                return Err(PersistenceError::InvalidDatabase(format!(
                    "unknown assessment verdict {other}"
                )));
            }
        };
        Ok(AiAssessment {
            verdict,
            confidence: self.confidence,
            intent: self.intent,
            reasoning_summary: self.reasoning_summary,
            evidence: decode(&self.evidence_json)?,
            risks: decode(&self.risks_json)?,
            alternative: self.alternative,
            questions: decode(&self.questions_json)?,
            requires_human_decision: self.requires_human_decision,
            assessed_at: Timestamp::from_unix_millis(self.assessed_at_ms),
            assessor: decode(&self.assessor_json)?,
        })
    }
}

fn side_str(side: AnchorSide) -> &'static str {
    match side {
        AnchorSide::Original => "original",
        AnchorSide::Version => "version",
    }
}

fn insert_annotation_row(tx: &Transaction<'_>, annotation: &Annotation) -> Result<()> {
    tx.execute(
        "INSERT INTO annotations(
             id, session_id, version_id, target_type, file_path, anchor_side,
             anchor_start_line, anchor_end_line, anchor_json, body, author_json,
             created_at_ms, edited_at_ms, status, stale, implementation_status, annotation_json
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)",
        params_from_iter(insert_params(annotation)?),
    )?;
    Ok(())
}

fn text(value: impl Into<String>) -> Value {
    Value::Text(value.into())
}

fn opt_text(value: Option<String>) -> Value {
    match value {
        Some(text) => Value::Text(text),
        None => Value::Null,
    }
}

fn int(value: i64) -> Value {
    Value::Integer(value)
}

fn opt_int(value: Option<i64>) -> Value {
    match value {
        Some(value) => Value::Integer(value),
        None => Value::Null,
    }
}

fn insert_params(annotation: &Annotation) -> Result<Vec<Value>> {
    let target = annotation.target();
    let anchor = target.anchor();
    let anchor_json = anchor.map(encode).transpose()?;
    let (side, start, end) = match anchor {
        Some(anchor) => (
            Some(side_str(anchor.side).to_owned()),
            Some(i64::from(anchor.start_line)),
            Some(i64::from(anchor.end_line)),
        ),
        None => (None, None, None),
    };
    Ok(vec![
        text(annotation.id().to_string()),
        text(annotation.session_id().to_string()),
        text(annotation.version_id().to_string()),
        text(target.kind_name()),
        opt_text(target.file().map(str::to_owned)),
        opt_text(side),
        opt_int(start),
        opt_int(end),
        opt_text(anchor_json),
        text(annotation.body()),
        text(actor_json(annotation.author())?),
        int(millis(annotation.created_at())),
        opt_int(annotation.edited_at().map(millis)),
        text(annotation.status().as_str()),
        int(i64::from(annotation.is_stale())),
        text(annotation.implementation_status().as_str()),
        text(encode(annotation)?),
    ])
}

fn update_params(annotation: &Annotation) -> Result<Vec<Value>> {
    let mut values = insert_params(annotation)?;
    let first = values.remove(0);
    values.push(first);
    Ok(values)
}

fn clear_children(tx: &Transaction<'_>, id: AnnotationId) -> Result<()> {
    let id = id.to_string();
    for table in [
        "replies",
        "ai_assessments",
        "human_decisions",
        "implementation_records",
    ] {
        let sql = format!("DELETE FROM {table} WHERE annotation_id = ?1");
        tx.execute(&sql, params![id])?;
    }
    clear_audit_rows(tx, "annotation", &id)
}

fn write_children(tx: &Transaction<'_>, annotation: &Annotation) -> Result<()> {
    let id = annotation.id().to_string();
    write_replies(tx, &id, annotation)?;
    write_assessments(tx, &id, annotation)?;
    write_decision(tx, &id, annotation)?;
    write_modification_records(tx, &id, annotation)?;
    insert_audit_rows(
        tx,
        annotation.session_id(),
        "annotation",
        &id,
        annotation.audit(),
    )
}

fn write_replies(tx: &Transaction<'_>, id: &str, annotation: &Annotation) -> Result<()> {
    let mut statement = tx.prepare(
        "INSERT INTO replies(annotation_id, seq, author_json, body, created_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5)",
    )?;
    for (seq, reply) in annotation.replies().iter().enumerate() {
        let seq = i64::try_from(seq).unwrap_or(i64::MAX);
        statement.execute(params![
            id,
            seq,
            actor_json(&reply.author)?,
            reply.body,
            millis(reply.created_at),
        ])?;
    }
    Ok(())
}

fn write_assessments(tx: &Transaction<'_>, id: &str, annotation: &Annotation) -> Result<()> {
    let mut statement = tx.prepare(
        "INSERT INTO ai_assessments(
             annotation_id, seq, verdict, confidence, intent, reasoning_summary,
             evidence_json, risks_json, alternative, questions_json,
             requires_human_decision, assessed_at_ms, assessor_json
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
    )?;
    for (seq, item) in annotation.assessments().iter().enumerate() {
        let seq = i64::try_from(seq).unwrap_or(i64::MAX);
        statement.execute(params![
            id,
            seq,
            item.verdict.as_str(),
            item.confidence,
            item.intent,
            item.reasoning_summary,
            encode(&item.evidence)?,
            encode(&item.risks)?,
            item.alternative,
            encode(&item.questions)?,
            i64::from(item.requires_human_decision),
            millis(item.assessed_at),
            actor_json(&item.assessor)?,
        ])?;
    }
    Ok(())
}

fn write_decision(tx: &Transaction<'_>, id: &str, annotation: &Annotation) -> Result<()> {
    let Some(decision) = annotation.human_decision() else {
        return Ok(());
    };
    tx.execute(
        "INSERT INTO human_decisions(annotation_id, decision_type, decision_json, decided_by_json, decided_at_ms, note, assessment_index)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            id,
            decision.kind.as_str(),
            encode(&decision.kind)?,
            actor_json(&decision.decided_by)?,
            millis(decision.decided_at),
            decision.note,
            decision
                .assessment_index
                .map(|index| i64::try_from(index).unwrap_or(i64::MAX)),
        ],
    )?;
    Ok(())
}

fn write_modification_records(
    tx: &Transaction<'_>,
    id: &str,
    annotation: &Annotation,
) -> Result<()> {
    let mut statement = tx.prepare(
        "INSERT INTO implementation_records(annotation_id, seq, at_ms, actor_json, version_id, summary, files_json)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
    )?;
    for (seq, record) in annotation.modifications().iter().enumerate() {
        let seq = i64::try_from(seq).unwrap_or(i64::MAX);
        statement.execute(params![
            id,
            seq,
            millis(record.at),
            actor_json(&record.actor)?,
            record.version_id.map(|version| version.to_string()),
            record.summary,
            encode(&record.files)?,
        ])?;
    }
    Ok(())
}

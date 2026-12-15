//! 强类型标识：对 UUID v7 字符串的 newtype 封装。
//!
//! 每个实体使用独立的标识类型，避免把 `VersionId` 误传给需要 `SessionId` 的接口。
//! `new()` 生成 UUID v7；`parse()` / `FromStr` 解析标准 UUID 字符串（建议为 v7）；
//! JSON 序列化为连字符分隔的 UUID 字符串。

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::error::DomainError;

macro_rules! define_id {
    (
        $(#[$meta:meta])*
        $name:ident, $kind:literal
    ) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(Uuid);

        impl $name {
            /// 生成新的 UUID v7 标识。
            pub fn new() -> Self {
                Self(Uuid::now_v7())
            }

            /// 解析 UUID 字符串；非法字符串返回 [`DomainError::InvalidId`]。
            pub fn parse(value: &str) -> Result<Self, DomainError> {
                Uuid::parse_str(value).map(Self).map_err(|_| DomainError::InvalidId {
                    kind: $kind,
                    value: value.to_owned(),
                })
            }

            /// 返回底层 UUID。
            pub fn as_uuid(&self) -> Uuid {
                self.0
            }
        }

        impl Default for $name {
            /// 等价于 [`Self::new`]：生成新的 UUID v7 标识。
            fn default() -> Self {
                Self::new()
            }
        }

        impl From<Uuid> for $name {
            fn from(value: Uuid) -> Self {
                Self(value)
            }
        }

        impl FromStr for $name {
            type Err = DomainError;

            fn from_str(s: &str) -> Result<Self, Self::Err> {
                Self::parse(s)
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "{}", self.0)
            }
        }
    };
}

define_id!(
    /// Review Session 的唯一标识。
    SessionId,
    "session"
);

define_id!(
    /// BaseSnapshot 的唯一标识。
    BaseSnapshotId,
    "base snapshot"
);

define_id!(
    /// Version 的唯一标识。
    VersionId,
    "version"
);

define_id!(
    /// Annotation 的唯一标识。
    AnnotationId,
    "annotation"
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uuid_v7_new_and_display_roundtrip() {
        let id = SessionId::new();
        let text = id.to_string();
        assert_eq!(text.len(), 36);
        // UUID v7 的版本半字节为 7（第 15 个字符）。
        assert_eq!(text.as_bytes()[14], b'7');
        assert_eq!(SessionId::parse(&text).unwrap(), id);
        assert_eq!(text.parse::<SessionId>().unwrap(), id);
        let json = serde_json::to_string(&id).unwrap();
        assert_eq!(json, format!("\"{text}\""));
        let back: SessionId = serde_json::from_str(&json).unwrap();
        assert_eq!(back, id);
    }

    #[test]
    fn different_id_types_are_distinct_and_invalid_parse_errors() {
        let uuid = Uuid::now_v7();
        let session = SessionId::from(uuid);
        let version = VersionId::from(uuid);
        assert_eq!(session.as_uuid(), version.as_uuid());
        assert!(matches!(
            AnnotationId::parse("not-a-uuid"),
            Err(DomainError::InvalidId {
                kind: "annotation",
                ..
            })
        ));
    }
}

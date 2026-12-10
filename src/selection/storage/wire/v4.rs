use super::super::model::{self, ModelBorrow};
use super::*;

fn schema(version: frame::Version) -> &'static str {
    if version == frame::Version::V5 {
        "acadrust-polyline2d-1"
    } else {
        "acadrust-leaf-1"
    }
}
named_map!(PointDisplay {
    mode: i16,
    size: f64
});
named_map!(ContextV4 { insertion_units: i16, linetype_scale: u64, point_display: Option<PointDisplay> });
named_map!(SelectionV4 {
    model_schema: String, namespace: String, roots: Vec<Key>, records: Vec<Record>,
    requirements: Vec<Requirement>, report: Vec<Evidence>, context: ContextV4,
});

enum PathToken {
    Key(String),
    Index(usize),
    Variant,
}
fn path_tokens(path: &serde_ignored::Path<'_>) -> Vec<PathToken> {
    use serde_ignored::Path;
    let (parent, token) = match path {
        Path::Root => return Vec::new(),
        Path::Seq { parent, index } => (parent, Some(PathToken::Index(*index))),
        Path::Map { parent, key } => (parent, Some(PathToken::Key(key.clone()))),
        Path::NewtypeVariant { parent } => (parent, Some(PathToken::Variant)),
        Path::Some { parent } | Path::NewtypeStruct { parent } => (parent, None),
    };
    let mut tokens = path_tokens(parent);
    tokens.extend(token);
    tokens
}
fn model_pointer(tokens: &[PathToken], body: &SelectionV4) -> Option<String> {
    // serde_ignored omits enum tags. Recover the closed model tag from the
    // already-read typed record, without a Value tree or geometry projection.
    let model = match tokens {
        [PathToken::Key(key), PathToken::Index(i), ..] if key == "records" => {
            body.records.get(*i).and_then(|r| match &r.payload {
                Payload::Entity(e) => Some(&e.0),
                _ => None,
            })
        }
        _ => None,
    };
    let mut parts = Vec::<String>::new();
    let mut variant_seen = false;
    for token in tokens {
        match token {
            PathToken::Key(key) => {
                if parts.last().is_some_and(|p| p == "color")
                    && matches!(
                        model.map(|e| e.common().color),
                        Some(crate::Color::Rgb { .. })
                    )
                {
                    parts.push("Rgb".into());
                }
                parts.push(key.clone());
            }
            PathToken::Index(i) => parts.push(i.to_string()),
            PathToken::Variant => {
                if variant_seen {
                    break;
                } // Closest known node for an unsupported nested carrier.
                let Some(tag) = model.and_then(super::super::super::entity_policy::model_tag)
                else {
                    break;
                };
                parts.push(tag.into());
                variant_seen = true;
            }
        }
    }
    Some(
        parts
            .into_iter()
            .map(|p| format!("/{}", p.replace('~', "~0").replace('/', "~1")))
            .collect(),
    )
}

pub(super) fn read(body: &[u8], version: frame::Version) -> Result<DocumentSelection> {
    let mut ignored = None;
    let mut d = rmp_serde::Deserializer::new(body);
    let w: SelectionV4 = serde_ignored::deserialize(super::super::strict::Strict(&mut d), |path| {
        if ignored.is_none() {
            ignored = Some((path_tokens(&path), path.to_string()));
        }
    })
    .map_err(|e| error(Kind::InvalidBody, e.to_string()))?;
    if let Some((tokens, description)) = ignored {
        let mut e = error(
            Kind::InvalidBody,
            format!("ignored model field at {description}"),
        );
        e.path = model_pointer(&tokens, &w);
        return Err(e);
    }
    if w.model_schema != schema(version) {
        return Err(error(Kind::UnsupportedVersion, "unsupported model schema"));
    }
    let point = w.context.point_display.map(|p| SelectionPointDisplay {
        mode: p.mode,
        size: p.size,
    });
    let mut selection = from_wire(Selection {
        namespace: w.namespace,
        roots: w.roots,
        records: w.records,
        requirements: w.requirements,
        report: w.report,
        context: Context {
            insertion_units: w.context.insertion_units,
            linetype_scale: w.context.linetype_scale,
        },
    })?;
    selection.context.point_display = point;
    Ok(selection)
}

enum PayloadBorrow<'a> {
    Legacy(Payload),
    Entity(ModelBorrow<'a>),
}
impl Serialize for PayloadBorrow<'_> {
    fn serialize<S: Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        match self {
            Self::Legacy(p) => p.serialize(s),
            Self::Entity(p) => ("entity", p).serialize(s),
        }
    }
}
#[derive(Serialize)]
struct RecordBorrow<'a> {
    key: Key,
    payload: PayloadBorrow<'a>,
}
#[derive(Serialize)]
struct SelectionBorrow<'a> {
    model_schema: &'static str,
    namespace: String,
    roots: Vec<Key>,
    records: Vec<RecordBorrow<'a>>,
    requirements: Vec<Requirement>,
    report: Vec<Evidence>,
    context: ContextV4,
}
pub(super) fn write(s: &DocumentSelection, version: frame::Version) -> Result<Vec<u8>> {
    let mut p = Projection {
        array_items: frame::VALUE_LIMIT,
        string_bytes: frame::BODY_LIMIT,
    };
    let w = SelectionBorrow {
        model_schema: schema(version),
        namespace: p.text(&s.namespace)?,
        roots: p.list(&s.roots, |_, k| Ok((*k).into()))?,
        records: p.list(&s.records, |p, r| {
            Ok(RecordBorrow {
                key: r.key.into(),
                payload: match &r.payload {
                    SelectionPayload::Entity(e) => PayloadBorrow::Entity(ModelBorrow(e)),
                    other => PayloadBorrow::Legacy(Payload::from_model(p, other)?),
                },
            })
        })?,
        requirements: p.list(&s.requirements, |p, r| {
            Ok(Requirement {
                source: r.source.into(),
                slot: Slot::try_from(&r.slot)?,
                source_handle: r.source_handle.map(|h| h.value()),
                source_name: p.optional_text(&r.source_name)?,
                disposition: (&r.disposition).into(),
            })
        })?,
        report: p.list(&s.report, |p, e| {
            Ok(Evidence {
                source: e.source.map(Into::into),
                slot: e.slot.as_ref().map(Slot::try_from).transpose()?,
                code: EvidenceCode(e.code),
                message: p.text(&e.message)?,
            })
        })?,
        context: ContextV4 {
            insertion_units: s.context.insertion_units,
            linetype_scale: s.context.linetype_scale.to_bits(),
            point_display: s.context.point_display.as_ref().map(|v| PointDisplay {
                mode: v.mode,
                size: v.size,
            }),
        },
    };
    model::measure(&w)?;
    let mut out = frame::BoundedFrame::new(version);
    if let Err(e) = w.serialize(&mut rmp_serde::Serializer::new(&mut out).with_struct_map()) {
        return Err(error(
            if out.exceeded {
                Kind::LimitExceeded
            } else {
                Kind::InvalidSelection
            },
            e.to_string(),
        ));
    }
    out.finish()
}

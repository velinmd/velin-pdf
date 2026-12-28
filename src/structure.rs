use super::*;
/// Logical structure in PDF /K order. Custom roles are resolved via /RoleMap.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Structure {
    Element {
        role: String,
        language: Option<String>,
        alt: Option<String>,
        actual: Option<String>,
        children: Vec<Structure>,
    },
    Content {
        page: usize,
        mcid: i32,
    },
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Block {
    pub role: String,
    pub text: String,
    pub language: Option<String>,
    pub alt: Option<String>,
}
impl Document {
    pub fn structure(&self) -> Vec<Structure> {
        let Some(root) = self.root().get::<Dict>("StructTreeRoot") else {
            return vec![];
        };
        let mut tree = vec![];
        if let Some(k) = root.get("K") {
            let mut walk = Walk {
                doc: self,
                roles: root.get("RoleMap"),
                remaining: 100_000,
            };
            walk.visit(k, None, 0, &mut tree);
        }
        tree
    }
}
struct Walk<'a> {
    doc: &'a Document,
    roles: Option<Dict<'a>>,
    remaining: usize,
}
impl Walk<'_> {
    fn visit(
        &mut self,
        k: Object<'_>,
        page: Option<usize>,
        depth: usize,
        out: &mut Vec<Structure>,
    ) {
        if self.remaining == 0 || depth >= 64 {
            return;
        }
        self.remaining -= 1;
        match k {
            Object::Array(a) => {
                for item in a.iter::<Object>() {
                    if self.remaining == 0 {
                        break;
                    }
                    self.visit(item, page, depth + 1, out)
                }
            }
            Object::Dict(d) => {
                let page = d
                    .get_ref("Pg")
                    .and_then(|r| self.doc.pages.get(&r).copied())
                    .or(page);
                if let Some(role) = name(&d, "S") {
                    let role = self
                        .roles
                        .as_ref()
                        .and_then(|m| name(m, &role))
                        .unwrap_or(role);
                    let mut children = vec![];
                    if let Some(k) = d.get("K") {
                        self.visit(k, page, depth + 1, &mut children)
                    }
                    out.push(Structure::Element {
                        role,
                        children,
                        language: string(&d, "Lang"),
                        alt: string(&d, "Alt"),
                        actual: string(&d, "ActualText"),
                    });
                } else if !d.contains_key("Stm")
                    && let (Some(page), Some(mcid)) = (page, d.get("MCID"))
                {
                    out.push(Structure::Content { page, mcid })
                }
            }
            v => {
                if let (Some(page), Some(mcid)) = (page, v.into_i32()) {
                    out.push(Structure::Content { page, mcid })
                }
            }
        }
    }
}
impl PageText {
    /// Use the document's logical tree where available. Tables remain structured
    /// in Document::structure; this projection emits sequential blocks.
    pub fn reflow(&self, tree: &[Structure]) -> Vec<Block> {
        fn walk(
            nodes: &[Structure],
            page: usize,
            marked: &HashMap<i32, String>,
            lang: Option<String>,
            out: &mut Vec<Block>,
        ) -> bool {
            let mut found = false;
            for node in nodes {
                match node {
                    Structure::Content { page: p, mcid } if *p == page => {
                        found = true;
                        if let Some(text) = marked.get(mcid) {
                            out.push(Block {
                                role: "Span".into(),
                                language: lang.clone(),
                                text: text.clone(),
                                alt: None,
                            })
                        }
                    }
                    Structure::Element {
                        role,
                        language,
                        alt,
                        actual,
                        children,
                    } => {
                        let language = language.clone().or_else(|| lang.clone());
                        let start = out.len();
                        if walk(children, page, marked, language.clone(), out) {
                            found = true;
                            if actual.is_some()
                                || alt.is_some()
                                || !matches!(
                                    role.as_str(),
                                    "Document"
                                        | "Part"
                                        | "Sect"
                                        | "Div"
                                        | "Table"
                                        | "TR"
                                        | "TBody"
                                        | "THead"
                                        | "L"
                                        | "LI"
                                )
                            {
                                let text = actual.clone().unwrap_or_else(|| {
                                    out[start..]
                                        .iter()
                                        .map(|b| b.text.as_str())
                                        .collect::<Vec<_>>()
                                        .join(" ")
                                });
                                out.truncate(start);
                                out.push(Block {
                                    role: role.clone(),
                                    language,
                                    text,
                                    alt: alt.clone(),
                                });
                            }
                        }
                    }
                    _ => {}
                }
            }
            found
        }
        let mut marked: HashMap<i32, String> = HashMap::new();
        let mut end = 0;
        for g in &self.glyphs {
            if let Some(id) = g.mcid {
                let s = marked.entry(id).or_default();
                if !s.is_empty() && end != g.range.start {
                    s.push(' ')
                }
                s.push_str(&self.text[g.range.clone()]);
            }
            end = g.range.end;
        }
        let mut blocks = vec![];
        walk(tree, self.page, &marked, None, &mut blocks);
        if blocks.is_empty() {
            for p in &self.paragraphs {
                blocks.push(Block {
                    role: "P".into(),
                    language: None,
                    text: self.text[p.range.clone()].into(),
                    alt: None,
                })
            }
        }
        blocks
    }
}

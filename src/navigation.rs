use super::*;
use hayro::hayro_syntax::object::String as PdfString;
use std::collections::{BTreeMap, HashSet};

pub(crate) fn decode(b: &[u8]) -> String {
    if b.starts_with(&[254, 255]) || b.starts_with(&[255, 254]) {
        let units: Vec<_> = b[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|p| {
                if b[0] == 254 {
                    u16::from_be_bytes([p[0], p[1]])
                } else {
                    u16::from_le_bytes([p[0], p[1]])
                }
            })
            .collect();
        return String::from_utf16_lossy(&units);
    }
    if let Some(b) = b.strip_prefix(&[239, 187, 191]) {
        return String::from_utf8_lossy(b).into_owned();
    }
    b.iter()
        .map(|&c| match c {
            24..=31 => "˘ˇˆ˙˝˛˚˜".chars().nth(c as usize - 24).unwrap_or('�'),
            128..=160 => "•†‡…—–ƒ⁄‹›−‰„“”‘’‚™ﬁﬂŁŒŠŸŽıłœšž�€"
                .chars()
                .nth(c as usize - 128)
                .unwrap_or('�'),
            _ => char::from(c),
        })
        .collect()
}
pub(crate) fn string(d: &Dict<'_>, k: &str) -> Option<String> {
    d.get::<PdfString>(k).map(|v| decode(v.as_bytes()))
}
pub(crate) fn name(d: &Dict<'_>, k: &str) -> Option<String> {
    d.get::<Name>(k).map(|v| v.as_str().to_owned())
}
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Metadata {
    pub title: Option<String>,
    pub author: Option<String>,
    pub subject: Option<String>,
    pub keywords: Option<String>,
    pub creator: Option<String>,
    pub producer: Option<String>,
    pub created: Option<String>,
    pub modified: Option<String>,
    pub language: Option<String>,
    /// The catalog metadata stream, independent of the legacy document fields.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub xmp: Option<crate::Xmp>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Destination {
    pub page: usize,
    /// Optional target in visible page space. Missing coordinates stay unspecified.
    pub x: Option<f64>,
    pub y: Option<f64>,
    pub zoom: Option<f64>,
    pub fit: String,
}
/// Untrusted data. The engine never opens a URL, launches a file or executes an action.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Target {
    Internal(Destination),
    Uri(String),
    Remote {
        file: String,
        page: Option<usize>,
        name: Option<String>,
    },
    Named(String),
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Outline {
    pub title: String,
    pub target: Option<Target>,
    pub children: Vec<Outline>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Link {
    pub bounds: Rect,
    pub target: Target,
}

fn label(n: u32, style: &str) -> String {
    let s = match style {
        "A" | "a" if (1..=26000).contains(&n) => char::from(b'A' + ((n - 1) % 26) as u8)
            .to_string()
            .repeat(n.div_ceil(26) as usize),
        "R" | "r" if n <= 3999 => {
            let mut s = String::new();
            let mut n = n;
            for (v, c) in [
                (1000, "M"),
                (900, "CM"),
                (500, "D"),
                (400, "CD"),
                (100, "C"),
                (90, "XC"),
                (50, "L"),
                (40, "XL"),
                (10, "X"),
                (9, "IX"),
                (5, "V"),
                (4, "IV"),
                (1, "I"),
            ] {
                while n >= v {
                    s.push_str(c);
                    n -= v
                }
            }
            s
        }
        "" => String::new(),
        _ => n.to_string(),
    };
    if matches!(style, "a" | "r") {
        s.to_ascii_lowercase()
    } else {
        s
    }
}
fn walk_tree<'a>(root: Dict<'a>, key: &str, mut pair: impl FnMut(Object<'a>, Object<'a>)) {
    let mut pending = vec![root];
    let mut visited = HashSet::new();
    while let Some(node) = pending.pop() {
        if !visited.insert(node.data().as_ptr()) {
            continue;
        }
        if visited.len() > 100_000 {
            break;
        }
        if let Some(items) = node.get::<Array>(key) {
            let mut it = items.iter::<Object>();
            while let (Some(k), Some(v)) = (it.next(), it.next()) {
                pair(k, v)
            }
        }
        if let Some(kids) = node.get::<Array>("Kids") {
            pending.extend(
                kids.filter_iter::<Dict>()
                    .take(100_000usize.saturating_sub(pending.len())),
            )
        }
    }
}
fn key(o: &Object<'_>) -> Option<Vec<u8>> {
    match o {
        Object::Name(n) => Some(n.to_vec()),
        Object::String(s) => Some(s.as_bytes().to_vec()),
        _ => None,
    }
}
impl Document {
    pub fn metadata(&self) -> Metadata {
        let m = self.pdf.metadata();
        let date = |d: hayro::hayro_syntax::object::DateTime| {
            format!(
                "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}{:+03}:{:02}",
                d.year,
                d.month,
                d.day,
                d.hour,
                d.minute,
                d.second,
                d.utc_offset_hour,
                d.utc_offset_minute
            )
        };
        Metadata {
            title: m.title.as_deref().map(decode),
            author: m.author.as_deref().map(decode),
            subject: m.subject.as_deref().map(decode),
            keywords: m.keywords.as_deref().map(decode),
            creator: m.creator.as_deref().map(decode),
            producer: m.producer.as_deref().map(decode),
            created: m.creation_date.map(date),
            modified: m.modification_date.map(date),
            language: string(&self.root(), "Lang"),
            xmp: self.xmp(),
        }
    }
    pub fn page_labels(&self) -> &[String] {
        self.labels.get_or_init(|| {
            let mut sections = BTreeMap::new();
            if let Some(labels) = self.root().get::<Dict>("PageLabels") {
                walk_tree(labels, "Nums", |k, v| {
                    if let (Some(index), Some(d)) = (k.into_i32(), v.into_dict()) {
                        sections.insert(
                            index as usize,
                            (
                                string(&d, "P").unwrap_or_default(),
                                name(&d, "S").unwrap_or_default(),
                                d.get::<i32>("St").unwrap_or(1).max(1) as u32,
                            ),
                        );
                    }
                });
            }
            (0..self.page_count())
                .map(|i| {
                    if let Some((&start, (prefix, style, n))) = sections.range(..=i).next_back() {
                        format!(
                            "{}{}",
                            prefix,
                            label(n.saturating_add((i - start) as u32), style)
                        )
                    } else {
                        (i + 1).to_string()
                    }
                })
                .collect()
        })
    }
    pub fn page_by_label(&self, label: &str) -> Option<usize> {
        self.page_labels().iter().position(|v| v == label)
    }
    fn explicit(&self, o: Object<'_>) -> Option<Destination> {
        let a = match o {
            Object::Dict(d) => d.get::<Array>("D")?,
            other => other.into_array()?,
        };
        let page = match a.raw_iter().next()? {
            MaybeRef::Ref(r) => *self.pages.get(&r)?,
            MaybeRef::NotRef(o) => usize::try_from(o.into_i32()?).ok()?,
        };
        let p = self.page(page).ok()?;
        let mut it = a.iter::<Object>().skip(1);
        let fit = it.next()?.into_name()?.as_str().to_owned();
        let mut number = || it.next()?.into_number().map(|v| v.as_f64());
        let (x, y, zoom) = match fit.as_str() {
            "XYZ" => (number(), number(), number().filter(|z| *z > 0.)),
            "FitH" | "FitBH" => (None, number(), None),
            "FitV" | "FitBV" => (number(), None, None),
            "FitR" => {
                let left = number();
                number();
                number();
                (left, number(), None)
            }
            _ => (None, None, None),
        };
        let at = p.from_pdf(Point::new(x.unwrap_or_default(), y.unwrap_or_default()));
        let swap = p.transform.as_coeffs()[0] == 0.;
        let (x, y) = if swap {
            (y.map(|_| at.x), x.map(|_| at.y))
        } else {
            (x.map(|_| at.x), y.map(|_| at.y))
        };
        Some(Destination {
            page,
            fit,
            x,
            y,
            zoom,
        })
    }
    fn destination(&self, o: Object<'_>) -> Option<Destination> {
        let Some(k) = key(&o) else {
            return self.explicit(o);
        };
        self.destinations
            .get_or_init(|| {
                let mut map = HashMap::new();
                if let Some(old) = self.root().get::<Dict>("Dests") {
                    for k in old.keys() {
                        if let Some(v) = old.get::<Object>(&k).and_then(|v| self.explicit(v)) {
                            map.insert(k.to_vec(), v);
                        }
                    }
                }
                if let Some(tree) = self
                    .root()
                    .get::<Dict>("Names")
                    .and_then(|d| d.get::<Dict>("Dests"))
                {
                    walk_tree(tree, "Names", |k, v| {
                        if let (Some(k), Some(dst)) = (key(&k), self.explicit(v)) {
                            map.insert(k, dst);
                        }
                    });
                }
                map
            })
            .get(&k)
            .cloned()
    }
    pub(crate) fn target(&self, d: &Dict<'_>) -> Option<Target> {
        if let Some(o) = d.get::<Object>("Dest") {
            return self.destination(o).map(Target::Internal);
        }
        let a = d.get::<Dict>("A")?;
        match name(&a, "S")?.as_str() {
            "GoTo" => self.destination(a.get("D")?).map(Target::Internal),
            "URI" => Some(Target::Uri(string(&a, "URI")?)),
            "Named" => Some(Target::Named(name(&a, "N")?)),
            "GoToR" => {
                let file = string(&a, "F").or_else(|| {
                    let f = a.get::<Dict>("F")?;
                    string(&f, "UF").or_else(|| string(&f, "F"))
                })?;
                let dest = a.get::<Object>("D")?;
                let name = key(&dest).map(|b| decode(&b));
                let page = dest
                    .into_array()
                    .and_then(|a| a.iter::<i32>().next())
                    .and_then(|n| n.try_into().ok());
                Some(Target::Remote { file, name, page })
            }
            _ => None,
        }
    }
    pub fn outline(&self) -> Vec<Outline> {
        fn walk(
            doc: &Document,
            d: Dict<'_>,
            seen: &mut HashSet<usize>,
            depth: usize,
        ) -> Vec<Outline> {
            let mut out = vec![];
            let mut current = d.get::<Dict>("First");
            while let Some(item) = current {
                if depth >= 64
                    || seen.len() >= 100_000
                    || !seen.insert(item.data().as_ptr() as usize)
                {
                    break;
                }
                out.push(Outline {
                    title: string(&item, "Title").unwrap_or_default(),
                    target: doc.target(&item),
                    children: walk(doc, item.clone(), seen, depth + 1),
                });
                current = item.get("Next");
            }
            out
        }
        self.root()
            .get("Outlines")
            .map(|d| walk(self, d, &mut HashSet::new(), 0))
            .unwrap_or_default()
    }
}

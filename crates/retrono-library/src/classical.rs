#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedClassical {
    pub work_title: String,
    pub movement_no: Option<u32>,
    pub movement_title: Option<String>,
    pub catalog_no: Option<String>,
    pub musical_key: Option<String>,
}

const FORMS: &[&str] = &[
    "symphony",
    "concerto",
    "sonata",
    "quartet",
    "quintet",
    "trio",
    "suite",
    "prelude",
    "fugue",
    "nocturne",
    "etude",
    "étude",
    "mass",
    "requiem",
    "partita",
    "variations",
    "overture",
    "rhapsody",
    "ballade",
    "fantasia",
    "serenade",
    "divertimento",
    "cantata",
    "oratorio",
    "cello suite",
    "violin partita",
];

const TEMPOS: &[&str] = &[
    "allegro",
    "adagio",
    "andante",
    "presto",
    "largo",
    "lento",
    "moderato",
    "vivace",
    "scherzo",
    "finale",
    "menuetto",
    "minuet",
    "rondo",
    "sarabande",
    "courante",
    "allemande",
    "gigue",
    "aria",
    "kyrie",
    "gloria",
    "credo",
    "sanctus",
    "agnus",
];

const CATALOG_PREFIXES: &[&str] = &[
    "BWV", "Op.", "Op ", "KV", "K.", "Hob.", "RV", "HWV", "WoO", "D.", "S.",
];

/// Multi-strategy classical Work/Movement parser:
/// 1. Explicit `WORK` / `MOVEMENT` / `MOVEMENTNUMBER` tags.
/// 2. Structural title heuristics (`:` / ` — ` / ` - `) with Roman numerals, digits, or tempo markings.
pub fn parse_work_and_movement(
    title: &str,
    tag_work: Option<&str>,
    tag_movement: Option<&str>,
    tag_movement_no: Option<u32>,
    composer: Option<&str>,
) -> Option<ParsedClassical> {
    let title = title.trim();
    if let Some(work) = tag_work.map(str::trim).filter(|s| !s.is_empty()) {
        let movement = tag_movement
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| strip_work_prefix(title, work));
        return Some(ParsedClassical {
            work_title: work.to_string(),
            movement_no: tag_movement_no.or_else(|| movement.as_deref().and_then(parse_leading_num)),
            movement_title: movement,
            catalog_no: extract_catalog_no(work),
            musical_key: extract_key(work),
        });
    }

    for sep in [": ", " — ", " – ", " - "] {
        let Some((left, right)) = title.split_once(sep) else {
            continue;
        };
        let work = left.trim();
        let mov = right.trim();
        if work.len() < 4 || mov.is_empty() {
            continue;
        }
        let work_lower = work.to_lowercase();
        let looks_classical_work = FORMS.iter().any(|f| work_lower.contains(f))
            || extract_catalog_no(work).is_some();
        let mov_num = parse_leading_num(mov);
        let mov_lower = mov.to_lowercase();
        let starts_tempo = TEMPOS.iter().any(|t| mov_lower.starts_with(t));
        let has_composer = composer.is_some_and(|c| !c.trim().is_empty());

        if (looks_classical_work || has_composer) && (mov_num.is_some() || starts_tempo) {
            return Some(ParsedClassical {
                work_title: work.to_string(),
                movement_no: mov_num,
                movement_title: Some(mov.to_string()),
                catalog_no: extract_catalog_no(work),
                musical_key: extract_key(work),
            });
        }
    }

    None
}

fn strip_work_prefix(title: &str, work: &str) -> Option<String> {
    if let Some(rest) = title.strip_prefix(work) {
        let trimmed = rest.trim_start_matches([':', '-', '–', '—', ' ']).trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    None
}

fn parse_leading_num(s: &str) -> Option<u32> {
    let token = s.split_whitespace().next()?.trim_end_matches(['.', ')', ':']);
    if let Ok(n) = token.parse::<u32>() {
        if (1..=60).contains(&n) {
            return Some(n);
        }
    }
    roman_to_u32(token)
}

fn roman_to_u32(s: &str) -> Option<u32> {
    let up = s.to_ascii_uppercase();
    match up.as_str() {
        "I" => Some(1),
        "II" => Some(2),
        "III" => Some(3),
        "IV" => Some(4),
        "V" => Some(5),
        "VI" => Some(6),
        "VII" => Some(7),
        "VIII" => Some(8),
        "IX" => Some(9),
        "X" => Some(10),
        "XI" => Some(11),
        "XII" => Some(12),
        _ => None,
    }
}

pub fn extract_catalog_no(text: &str) -> Option<String> {
    for prefix in CATALOG_PREFIXES {
        if let Some(idx) = text.find(prefix) {
            let after = text[idx + prefix.len()..].trim_start();
            let digits: String = after
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '/' || *c == '.')
                .collect();
            if digits.chars().any(|c| c.is_ascii_digit()) {
                return Some(format!("{} {}", prefix.trim(), digits.trim_end_matches('.')));
            }
        }
    }
    None
}

pub fn extract_key(text: &str) -> Option<String> {
    let lower = text.to_lowercase();
    let idx = lower.find(" in ")?;
    let rest = &text[idx + 4..];
    let mut parts = rest.split_whitespace();
    let tonic = parts.next()?;
    let mode = parts.next()?.trim_matches([',', ':', ';', '.', ')']);
    let mode_l = mode.to_lowercase();
    if matches!(mode_l.as_str(), "major" | "minor")
        && matches!(
            tonic.chars().next(),
            Some('A'..='G' | 'a'..='g')
        )
        && tonic.len() <= 6
    {
        return Some(format!("{tonic} {mode_l}"));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_tags_group_work_and_extract_catalog_and_key() {
        let p = parse_work_and_movement(
            "I. Allegro ma non troppo",
            Some("Symphony No. 9 in D minor, Op. 125"),
            Some("I. Allegro ma non troppo"),
            Some(1),
            Some("Ludwig van Beethoven"),
        )
        .unwrap();
        assert_eq!(p.work_title, "Symphony No. 9 in D minor, Op. 125");
        assert_eq!(p.movement_no, Some(1));
        assert_eq!(p.catalog_no.as_deref(), Some("Op. 125"));
        assert_eq!(p.musical_key.as_deref(), Some("D minor"));
    }

    #[test]
    fn title_heuristics_split_roman_and_tempo_markings() {
        let a = parse_work_and_movement(
            "Cello Suite No. 1 in G major, BWV 1007: I. Prelude",
            None,
            None,
            None,
            Some("Johann Sebastian Bach"),
        )
        .unwrap();
        assert_eq!(a.work_title, "Cello Suite No. 1 in G major, BWV 1007");
        assert_eq!(a.movement_no, Some(1));
        assert_eq!(a.catalog_no.as_deref(), Some("BWV 1007"));
        assert_eq!(a.musical_key.as_deref(), Some("G major"));

        let b = parse_work_and_movement(
            "Eine kleine Nachtmusik, K. 525 - Allegro",
            None,
            None,
            None,
            None,
        )
        .unwrap();
        assert_eq!(b.catalog_no.as_deref(), Some("K. 525"));
        assert_eq!(b.movement_title.as_deref(), Some("Allegro"));
    }

    #[test]
    fn non_classical_tracks_do_not_false_positive() {
        assert!(parse_work_and_movement("Blue in Green", None, None, None, None).is_none());
        assert!(parse_work_and_movement("Chapter 1: Hello World", None, None, None, None).is_none());
    }
}

//! 21-category automatic book classification (desktop parity with Android).
//!
//! Rules are embedded from the shared `core-common/src/main/assets/category_rules.json`
//! asset at build time and validated with the same contract as Android's
//! `CategoryClassifier`: exactly 5 zones (A~E), exactly 21 categories with ids
//! 1..=21, zone colours matching their category colours, normalized keywords
//! and CLC prefixes. Unknown metadata falls back to `default_category_id`
//! (`文学与小说`) and callers may apply an explicit manual override.

use std::collections::{BTreeMap, HashSet};

use serde::Deserialize;

pub const EMBEDDED_RULES_JSON: &str =
    include_str!("../../../../../core-common/src/main/assets/category_rules.json");
pub const CATEGORY_COUNT: usize = 21;
pub const ZONE_COUNT: usize = 5;
pub const UNKNOWN_FALLBACK_CATEGORY_ID: i32 = 1;

const TITLE_WEIGHT: f64 = 5.0;
const AUTHOR_WEIGHT: f64 = 3.0;
const PUBLISHER_WEIGHT: f64 = 3.5;
const DESCRIPTION_WEIGHT: f64 = 1.25;
const CLC_BASE_WEIGHT: f64 = 6.0;
const CLC_EXTRA_WEIGHT: f64 = 2.0;
const SCORE_EPSILON: f64 = 1.0e-9;

/// A~E spatial colour zone definition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZoneRule {
    pub code: String,
    pub name: String,
    pub color_hex: String,
}

/// One of the 21 fixed book categories with its weighted classification rules.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CategoryRule {
    pub id: i32,
    pub name: String,
    pub zone: String,
    pub color_hex: String,
    pub title_keywords: Vec<String>,
    pub author_keywords: Vec<String>,
    pub publisher_keywords: Vec<String>,
    pub description_keywords: Vec<String>,
    pub clc_prefixes: Vec<String>,
}

/// Metadata used for automatic classification (all fields optional).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BookClassificationInput {
    pub title: String,
    pub author: String,
    pub publisher: String,
    pub description: String,
    pub clc_code: String,
}

/// Classification output, including audit signals for tests and debugging.
#[derive(Debug, Clone, PartialEq)]
pub struct CategoryClassification {
    pub category_id: i32,
    pub category_name: String,
    pub zone: String,
    pub color_hex: String,
    pub score: f64,
    pub matched_signals: Vec<String>,
    pub is_manual_override: bool,
    pub is_fallback: bool,
}

/// Errors returned while loading category rules.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ClassifierError {
    #[error("invalid category rules JSON: {0}")]
    Json(String),
    #[error("invalid category rules: {0}")]
    Invalid(String),
}

#[derive(Debug, Deserialize)]
struct RawRulesFile {
    version: i32,
    #[serde(default = "default_category_id")]
    default_category_id: i32,
    zones: BTreeMap<String, RawZone>,
    categories: Vec<RawCategory>,
}

#[derive(Debug, Deserialize)]
struct RawZone {
    name: String,
    color_hex: String,
}

#[derive(Debug, Deserialize)]
struct RawCategory {
    id: i32,
    name: String,
    zone: String,
    color_hex: String,
    #[serde(default)]
    title_keywords: Vec<String>,
    #[serde(default)]
    author_keywords: Vec<String>,
    #[serde(default)]
    publisher_keywords: Vec<String>,
    #[serde(default)]
    description_keywords: Vec<String>,
    #[serde(default)]
    clc_prefixes: Vec<String>,
}

fn default_category_id() -> i32 {
    UNKNOWN_FALLBACK_CATEGORY_ID
}

fn invalid(message: impl Into<String>) -> ClassifierError {
    ClassifierError::Invalid(message.into())
}

/// Rule engine that maps ebook metadata to the fixed 21 categories.
#[derive(Debug, Clone)]
pub struct CategoryClassifier {
    zones: BTreeMap<String, ZoneRule>,
    categories: Vec<CategoryRule>,
    default_category_id: i32,
    default_rule_index: usize,
}

impl CategoryClassifier {
    /// Parses the rules embedded from Android's shared asset at compile time.
    pub fn from_embedded_rules() -> Result<Self, ClassifierError> {
        Self::from_json(EMBEDDED_RULES_JSON)
    }

    /// Parses and validates a `category_rules.json` document.
    pub fn from_json(json: &str) -> Result<Self, ClassifierError> {
        let root: RawRulesFile = serde_json::from_str(json)
            .map_err(|error| ClassifierError::Json(error.to_string()))?;
        if root.version != 1 {
            return Err(invalid(format!(
                "unsupported category rules version: {}",
                root.version
            )));
        }

        let mut zones = BTreeMap::new();
        for (raw_code, raw_zone) in root.zones {
            let code = raw_code.trim().to_uppercase();
            if !is_expected_zone(&code) {
                return Err(invalid(format!("unexpected zone code: {code}")));
            }
            if zones.contains_key(&code) {
                return Err(invalid(format!("duplicate zone code: {code}")));
            }
            let name = raw_zone.name.trim().to_owned();
            if name.is_empty() {
                return Err(invalid(format!("zone {code} has an empty name")));
            }
            let color_hex = raw_zone.color_hex.trim().to_uppercase();
            if !is_hex_color(&color_hex) {
                return Err(invalid(format!("invalid zone color: {color_hex}")));
            }
            zones.insert(
                code.clone(),
                ZoneRule {
                    code,
                    name,
                    color_hex,
                },
            );
        }
        let expected_zones: HashSet<&str> = ["A", "B", "C", "D", "E"].into_iter().collect();
        if zones.len() != ZONE_COUNT
            || zones.keys().map(String::as_str).collect::<HashSet<_>>() != expected_zones
        {
            return Err(invalid("expected exactly zones A~E"));
        }

        if root.categories.len() != CATEGORY_COUNT {
            return Err(invalid(format!(
                "expected exactly {CATEGORY_COUNT} categories, got {}",
                root.categories.len()
            )));
        }
        let mut categories = Vec::with_capacity(CATEGORY_COUNT);
        let mut seen_ids = HashSet::with_capacity(CATEGORY_COUNT);
        let mut seen_names = HashSet::with_capacity(CATEGORY_COUNT);
        for raw in root.categories {
            if !(1..=CATEGORY_COUNT as i32).contains(&raw.id) {
                return Err(invalid(format!(
                    "category id out of range: {}",
                    raw.id
                )));
            }
            if !seen_ids.insert(raw.id) {
                return Err(invalid(format!("duplicate category id: {}", raw.id)));
            }
            let name = raw.name.trim().to_owned();
            if name.is_empty() || !seen_names.insert(name.clone()) {
                return Err(invalid(format!(
                    "invalid or duplicate category name: {name}"
                )));
            }
            let zone_code = raw.zone.trim().to_uppercase();
            let Some(zone_rule) = zones.get(&zone_code) else {
                return Err(invalid(format!(
                    "unknown zone {zone_code} for category {}",
                    raw.id
                )));
            };
            let color_hex = raw.color_hex.trim().to_uppercase();
            if !is_hex_color(&color_hex) || color_hex != zone_rule.color_hex {
                return Err(invalid(format!(
                    "category {} color {color_hex} does not match zone {} color {}",
                    raw.id, zone_code, zone_rule.color_hex
                )));
            }
            categories.push(CategoryRule {
                id: raw.id,
                name,
                zone: zone_code,
                color_hex,
                title_keywords: normalize_keywords(raw.title_keywords),
                author_keywords: normalize_keywords(raw.author_keywords),
                publisher_keywords: normalize_keywords(raw.publisher_keywords),
                description_keywords: normalize_keywords(raw.description_keywords),
                clc_prefixes: normalize_clc_prefixes(raw.clc_prefixes),
            });
        }
        let expected_ids: HashSet<i32> = (1..=CATEGORY_COUNT as i32).collect();
        if seen_ids != expected_ids {
            return Err(invalid(format!(
                "category ids must cover 1..={CATEGORY_COUNT}"
            )));
        }
        categories.sort_by_key(|rule| rule.id);
        let Some(default_rule_index) = categories
            .iter()
            .position(|rule| rule.id == root.default_category_id)
        else {
            return Err(invalid(format!(
                "unknown default_category_id: {}",
                root.default_category_id
            )));
        };

        Ok(Self {
            zones,
            categories,
            default_category_id: root.default_category_id,
            default_rule_index,
        })
    }

    pub fn zones(&self) -> &BTreeMap<String, ZoneRule> {
        &self.zones
    }

    pub fn categories(&self) -> &[CategoryRule] {
        &self.categories
    }

    pub fn default_category_id(&self) -> i32 {
        self.default_category_id
    }

    pub fn category(&self, category_id: i32) -> Option<&CategoryRule> {
        self.categories
            .iter()
            .find(|rule| rule.id == category_id)
    }

    pub fn zone(&self, zone_code: &str) -> Option<&ZoneRule> {
        self.zones.get(&zone_code.trim().to_uppercase())
    }

    pub fn zone_of(&self, category_id: i32) -> Option<&ZoneRule> {
        self.category(category_id)
            .and_then(|rule| self.zones.get(&rule.zone))
    }

    pub fn category_by_name(&self, name: &str) -> Option<&CategoryRule> {
        let trimmed = name.trim();
        self.categories.iter().find(|rule| rule.name == trimmed)
    }

    /// Classifies metadata. A `manual_category_id` always wins and marks the
    /// result as a manual override; an unknown manual id returns `None`.
    pub fn classify_with_manual(
        &self,
        input: &BookClassificationInput,
        manual_category_id: Option<i32>,
    ) -> Option<CategoryClassification> {
        if let Some(category_id) = manual_category_id {
            return self.manual_category(category_id);
        }
        Some(self.classify(input))
    }

    /// Classifies metadata using weighted keyword and CLC rules.
    pub fn classify(&self, input: &BookClassificationInput) -> CategoryClassification {
        let title = input.title.to_lowercase();
        let author = input.author.to_lowercase();
        let publisher = input.publisher.to_lowercase();
        let description = input.description.to_lowercase();
        let clc = normalize_clc(&input.clc_code);

        let mut best: Option<ScoredRule<'_>> = None;
        for rule in &self.categories {
            let scored = self.score_rule(rule, &title, &author, &publisher, &description, &clc);
            if scored.score <= 0.0 {
                continue;
            }
            if best
                .as_ref()
                .is_none_or(|current| is_better(&scored, current))
            {
                best = Some(scored);
            }
        }

        match best {
            None => {
                let rule = &self.categories[self.default_rule_index];
                rule.to_classification(0.0, Vec::new(), false, true)
            }
            Some(best) => best.rule.to_classification(
                best.score,
                best.signals,
                false,
                false,
            ),
        }
    }

    /// Explicit manual adjustment helper used by detail-page category edits.
    pub fn manual_category(&self, category_id: i32) -> Option<CategoryClassification> {
        self.category(category_id).map(|rule| {
            rule.to_classification(
                0.0,
                vec![format!("manual:{category_id}")],
                true,
                false,
            )
        })
    }

    fn score_rule<'a>(
        &self,
        rule: &'a CategoryRule,
        title: &str,
        author: &str,
        publisher: &str,
        description: &str,
        clc: &str,
    ) -> ScoredRule<'a> {
        let mut score = 0.0;
        let mut signals = Vec::new();

        score_field(
            "title",
            title,
            TITLE_WEIGHT,
            &rule.title_keywords,
            &mut score,
            &mut signals,
        );
        score_field(
            "author",
            author,
            AUTHOR_WEIGHT,
            &rule.author_keywords,
            &mut score,
            &mut signals,
        );
        score_field(
            "publisher",
            publisher,
            PUBLISHER_WEIGHT,
            &rule.publisher_keywords,
            &mut score,
            &mut signals,
        );
        score_field(
            "description",
            description,
            DESCRIPTION_WEIGHT,
            &rule.description_keywords,
            &mut score,
            &mut signals,
        );

        if !clc.is_empty() {
            let mut best_prefix: Option<&str> = None;
            for prefix in &rule.clc_prefixes {
                if prefix.is_empty() || !clc.starts_with(prefix.as_str()) {
                    continue;
                }
                let longer = best_prefix
                    .map(|current| prefix.chars().count() > current.chars().count())
                    .unwrap_or(true);
                if longer {
                    best_prefix = Some(prefix.as_str());
                }
            }
            if let Some(prefix) = best_prefix {
                let extra = prefix.chars().count().saturating_sub(1) as f64;
                score += CLC_BASE_WEIGHT + CLC_EXTRA_WEIGHT * extra;
                signals.push(format!("clc:{prefix}"));
            }
        }

        ScoredRule {
            rule,
            score,
            signals,
        }
    }
}

struct ScoredRule<'a> {
    rule: &'a CategoryRule,
    score: f64,
    signals: Vec<String>,
}

impl CategoryRule {
    fn to_classification(
        &self,
        score: f64,
        matched_signals: Vec<String>,
        is_manual_override: bool,
        is_fallback: bool,
    ) -> CategoryClassification {
        CategoryClassification {
            category_id: self.id,
            category_name: self.name.clone(),
            zone: self.zone.clone(),
            color_hex: self.color_hex.clone(),
            score,
            matched_signals,
            is_manual_override,
            is_fallback,
        }
    }
}

fn score_field(
    field_name: &str,
    text: &str,
    weight: f64,
    keywords: &[String],
    score: &mut f64,
    signals: &mut Vec<String>,
) {
    if text.is_empty() || keywords.is_empty() {
        return;
    }
    for keyword in matched_keywords(text, keywords) {
        *score += weight;
        signals.push(format!("{field_name}:{keyword}"));
    }
}

fn matched_keywords<'a>(text: &str, keywords: &'a [String]) -> Vec<&'a str> {
    let mut sorted: Vec<&str> = keywords.iter().map(String::as_str).collect();
    // Stable sort descending by length keeps source order for equal lengths,
    // matching Android's sortedByDescending { it.length }.
    sorted.sort_by(|left, right| {
        right
            .chars()
            .count()
            .cmp(&left.chars().count())
    });
    let mut matched: Vec<&'a str> = Vec::new();
    for keyword in sorted {
        if !keyword.is_empty()
            && text.contains(keyword)
            && !matched.iter().any(|existing| existing.contains(keyword))
        {
            matched.push(keyword);
        }
    }
    matched
}

fn is_better(candidate: &ScoredRule<'_>, current: &ScoredRule<'_>) -> bool {
    if candidate.score > current.score + SCORE_EPSILON {
        return true;
    }
    if candidate.score < current.score - SCORE_EPSILON {
        return false;
    }
    if candidate.signals.len() != current.signals.len() {
        return candidate.signals.len() > current.signals.len();
    }
    candidate.rule.id < current.rule.id
}

fn is_expected_zone(code: &str) -> bool {
    matches!(code, "A" | "B" | "C" | "D" | "E")
}

fn is_hex_color(value: &str) -> bool {
    let Some(hex) = value.strip_prefix('#') else {
        return false;
    };
    hex.len() == 6 && hex.chars().all(|ch| ch.is_ascii_hexdigit())
}

fn normalize_keywords(values: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut result = Vec::with_capacity(values.len());
    for raw in values {
        let keyword = raw.trim().to_lowercase();
        if !keyword.is_empty() && seen.insert(keyword.clone()) {
            result.push(keyword);
        }
    }
    result
}

fn normalize_clc_prefixes(values: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut result = Vec::with_capacity(values.len());
    for raw in values {
        let prefix = raw.trim().to_uppercase();
        if !prefix.is_empty() && seen.insert(prefix.clone()) {
            result.push(prefix);
        }
    }
    result
}

fn normalize_clc(code: &str) -> String {
    code.to_uppercase()
        .chars()
        .filter(|ch| ch.is_alphanumeric())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn classifier() -> CategoryClassifier {
        CategoryClassifier::from_embedded_rules().unwrap()
    }

    fn score_for(
        classifier: &CategoryClassifier,
        rule: &CategoryRule,
        input: &BookClassificationInput,
    ) -> (f64, Vec<String>) {
        let scored = classifier.score_rule(
            rule,
            &input.title.to_lowercase(),
            &input.author.to_lowercase(),
            &input.publisher.to_lowercase(),
            &input.description.to_lowercase(),
            &normalize_clc(&input.clc_code),
        );
        (scored.score, scored.signals)
    }

    #[test]
    fn embedded_rules_load_exactly_21_categories_and_5_zones() {
        let classifier = classifier();
        assert_eq!(classifier.categories().len(), CATEGORY_COUNT);
        assert_eq!(classifier.zones().len(), ZONE_COUNT);
        assert_eq!(classifier.default_category_id(), 1);
        assert_eq!(
            classifier
                .categories()
                .iter()
                .map(|rule| rule.id)
                .collect::<Vec<_>>(),
            (1..=21).collect::<Vec<_>>()
        );
        let mut names = HashSet::new();
        for rule in classifier.categories() {
            assert!(!rule.name.is_empty());
            assert!(names.insert(rule.name.clone()));
            let zone = classifier.zone(&rule.zone).unwrap();
            assert_eq!(rule.zone, zone.code);
            assert_eq!(rule.color_hex, zone.color_hex);
            assert!(rule
                .title_keywords
                .iter()
                .chain(&rule.description_keywords)
                .all(|keyword| keyword == &keyword.to_lowercase()
                    && keyword == keyword.trim()));
            assert!(!rule.title_keywords.is_empty());
            assert!(!rule.description_keywords.is_empty());
            assert!(!rule.clc_prefixes.is_empty());
        }
        assert!(classifier.category_by_name("文学与小说").is_some());
        assert!(classifier.zone_of(13).is_some_and(|zone| zone.code == "D"));
        assert!(classifier.zone("e").is_some_and(|zone| zone.code == "E"));
        assert!(classifier.category(0).is_none());
        assert!(classifier.category(22).is_none());
    }

    #[test]
    fn all_21_categories_and_every_keyword_hit_their_own_rule_at_100_percent() {
        let classifier = classifier();
        let mut total_keywords = 0usize;
        let mut matched_keywords = 0usize;
        let mut classified_categories = 0usize;

        for rule in classifier.categories() {
            let fields: [(&str, &Vec<String>); 4] = [
                ("title", &rule.title_keywords),
                ("author", &rule.author_keywords),
                ("publisher", &rule.publisher_keywords),
                ("description", &rule.description_keywords),
            ];
            for (field_name, keywords) in fields {
                for keyword in keywords {
                    total_keywords += 1;
                    let mut input = BookClassificationInput::default();
                    match field_name {
                        "title" => input.title = keyword.clone(),
                        "author" => input.author = keyword.clone(),
                        "publisher" => input.publisher = keyword.clone(),
                        "description" => input.description = keyword.clone(),
                        _ => unreachable!(),
                    }
                    let (score, signals) = score_for(&classifier, rule, &input);
                    if score > 0.0
                        && signals.contains(&format!("{field_name}:{keyword}"))
                        && score >= expected_weight(field_name) - 1.0e-9
                    {
                        matched_keywords += 1;
                    }
                }
            }
            for prefix in &rule.clc_prefixes {
                total_keywords += 1;
                let input = BookClassificationInput {
                    clc_code: format!("{prefix}123"),
                    ..BookClassificationInput::default()
                };
                let (score, signals) = score_for(&classifier, rule, &input);
                if score > 0.0 && signals.contains(&format!("clc:{prefix}")) {
                    matched_keywords += 1;
                }
            }

            // Every category is reachable from a realistic combined metadata
            // corpus and wins over all other 20 categories.
            let combined = BookClassificationInput {
                title: rule.title_keywords.join(" "),
                author: rule.author_keywords.join(" "),
                publisher: rule.publisher_keywords.join(" "),
                description: rule.description_keywords.join(" "),
                clc_code: rule
                    .clc_prefixes
                    .first()
                    .map(|prefix| format!("{prefix}123"))
                    .unwrap_or_default(),
            };
            let result = classifier.classify(&combined);
            assert_eq!(
                result.category_id, rule.id,
                "category #{} ({}) should win its own combined corpus",
                rule.id, rule.name
            );
            assert_eq!(result.zone, rule.zone);
            assert_eq!(result.color_hex, rule.color_hex);
            assert!(!result.is_fallback);
            assert!(!result.is_manual_override);
            classified_categories += 1;
        }

        assert_eq!(classified_categories, CATEGORY_COUNT);
        assert!(total_keywords > 0);
        assert_eq!(
            matched_keywords, total_keywords,
            "all embedded category keywords must match their owning rule"
        );
    }

    fn expected_weight(field_name: &str) -> f64 {
        match field_name {
            "title" => TITLE_WEIGHT,
            "author" => AUTHOR_WEIGHT,
            "publisher" => PUBLISHER_WEIGHT,
            "description" => DESCRIPTION_WEIGHT,
            _ => 0.0,
        }
    }

    #[test]
    fn unknown_metadata_uses_default_fallback_and_manual_override_wins() {
        let classifier = classifier();
        let fallback = classifier.classify(&BookClassificationInput {
            title: "ZZZ 未收录的标题".to_owned(),
            author: "佚名".to_owned(),
            ..BookClassificationInput::default()
        });
        assert_eq!(fallback.category_id, 1);
        assert_eq!(fallback.category_name, "文学与小说");
        assert_eq!(fallback.zone, "A");
        assert_eq!(fallback.color_hex, "#D97706");
        assert!(fallback.is_fallback);
        assert!(!fallback.is_manual_override);
        assert_eq!(fallback.score, 0.0);
        assert!(fallback.matched_signals.is_empty());

        let manual = classifier.manual_category(13).unwrap();
        assert_eq!(manual.category_id, 13);
        assert_eq!(manual.zone, "D");
        assert_eq!(manual.color_hex, "#7C3AED");
        assert!(manual.is_manual_override);
        assert!(!manual.is_fallback);
        assert_eq!(manual.matched_signals, vec!["manual:13"]);

        let input = BookClassificationInput {
            title: "三体".to_owned(),
            ..BookClassificationInput::default()
        };
        let overridden = classifier
            .classify_with_manual(&input, Some(17))
            .unwrap();
        assert_eq!(overridden.category_id, 17);
        assert!(overridden.is_manual_override);
        assert!(classifier.classify_with_manual(&input, Some(99)).is_none());
    }

    #[test]
    fn classification_uses_title_author_publisher_description_and_clc() {
        let classifier = classifier();
        let result = classifier.classify(&BookClassificationInput {
            title: "Rust 系统编程".to_owned(),
            author: "张伟".to_owned(),
            publisher: "机械工业出版社".to_owned(),
            description: "计算机 编程 操作系统 内核".to_owned(),
            clc_code: "TP312".to_owned(),
        });
        assert_eq!(result.category_id, 13);
        assert_eq!(result.zone, "D");
        assert!(result
            .matched_signals
            .iter()
            .any(|signal| signal == "clc:TP"));
        assert!(result.score > 10.0);

        // CLC normalization ignores separators and case.
        let by_clc = classifier.classify(&BookClassificationInput {
            clc_code: "tp-312.8".to_owned(),
            ..BookClassificationInput::default()
        });
        assert_eq!(by_clc.category_id, 13);
    }

    #[test]
    fn invalid_rule_documents_are_rejected() {
        let valid = EMBEDDED_RULES_JSON;
        assert!(matches!(
            CategoryClassifier::from_json("{"),
            Err(ClassifierError::Json(_))
        ));

        let wrong_version = valid.replacen("\"version\": 1", "\"version\": 2", 1);
        assert!(matches!(
            CategoryClassifier::from_json(&wrong_version),
            Err(ClassifierError::Invalid(_))
        ));

        let mut value: serde_json::Value = serde_json::from_str(valid).unwrap();
        value["categories"].as_array_mut().unwrap().pop();
        assert!(matches!(
            CategoryClassifier::from_json(&value.to_string()),
            Err(ClassifierError::Invalid(_))
        ));

        let mut value: serde_json::Value = serde_json::from_str(valid).unwrap();
        value["categories"][0]["color_hex"] = serde_json::json!("#000000");
        assert!(matches!(
            CategoryClassifier::from_json(&value.to_string()),
            Err(ClassifierError::Invalid(_))
        ));

        let mut value: serde_json::Value = serde_json::from_str(valid).unwrap();
        value["default_category_id"] = serde_json::json!(99);
        assert!(matches!(
            CategoryClassifier::from_json(&value.to_string()),
            Err(ClassifierError::Invalid(_))
        ));
    }
}

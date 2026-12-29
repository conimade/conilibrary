//! Hybrid on-device book classifier: deterministic rule funnel + lazy ONNX
//! semantic fallback (T50-T53).
//!
//! The funnel first intercepts journals/periodicals (id 20) and foreign
//! originals (id 19, or id 14 for language-learning material), then runs a
//! weighted keyword scorer over `dc:subject`, title, description and the first
//! 10 TOC entries. Only unresolved books instantiate the ONNX classifier, which
//! is dropped immediately when the batch finishes (zero resident memory).

pub mod prototype_embeddings;
pub mod semantic;

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use regex::Regex;

pub use prototype_embeddings::{
    PROTOTYPE_CATEGORY_IDS, PROTOTYPE_CATEGORY_NAMES, PROTOTYPE_COUNT, PROTOTYPE_DIM,
    PROTOTYPE_EMBEDDINGS,
};
pub use semantic::{
    active_semantic_classifiers, match_prototypes, prototype_scores, SemanticClassifier,
    SemanticError, MODEL_FILE_NAME, TOKENIZER_FILE_NAME,
};

/// Number of fixed categories in the classifier taxonomy.
pub const CLASSIFIER_CATEGORY_COUNT: usize = PROTOTYPE_COUNT;

/// Model taxonomy ids referenced by the deterministic funnel rules.
pub const CATEGORY_JOURNAL: usize = 20;
pub const CATEGORY_FOREIGN_ORIGINAL: usize = 19;
pub const CATEGORY_LANGUAGE_LEARNING: usize = 14;
pub const CATEGORY_DEFAULT: usize = 0;

/// Number of fixed categories in the app/desktop database taxonomy (1..=21).
pub const APP_CATEGORY_COUNT: usize = 21;

/// Maps a 0-based model taxonomy id (`PROTOTYPE_CATEGORY_NAMES`) onto the
/// existing app/desktop 1-based category id stored in the book database.
///
/// The app contract (`category_rules.json`) has 21 slightly different
/// categories (no standalone foreign-original/journal bucket), so the
/// classifier funnel still reports model ids for portability while import
/// boundaries persist this stable app-compatible mapping.
pub fn model_category_to_app_category(model_id: usize) -> u32 {
    match model_id {
        0 => 1,   // 文学与小说
        1 => 2,   // 历史与传记
        2 => 3,   // 哲学与宗教
        3 => 6,   // 经济、金融与商业 -> 经济与管理
        4 => 5,   // 法律 -> 政治与法律
        5 => 5,   // 政治、军事与社会 -> 政治与法律
        6 => 18,  // 心理学 -> 心理与成长
        7 => 13,  // 计算机与信息技术 -> 计算机与互联网
        8 => 9,   // 自然科学与科普 -> 数学与物理
        9 => 17,  // 医学与健康
        10 => 15, // 工程与技术 -> 机械与制造
        11 => 20, // 生活与休闲
        12 => 19, // 艺术与设计
        13 => 19, // 动漫与幽默 -> 艺术与设计
        14 => 4,  // 语言学习 -> 语言与文字
        15 => 7,  // 教育、考试与教辅 -> 社会与教育
        16 => 21, // 童书与青少年 -> 少儿与绘本
        17 => 2,  // 古籍与传统文化 -> 历史与传记
        18 => 18, // 成功/励志与个人成长 -> 心理与成长
        19 => 4,  // 进口原版书 -> 语言与文字
        20 => 7,  // 杂志/期刊 -> 社会与教育
        _ => 1,   // 文学与小说 fallback
    }
}

/// Returns the spatial zone (`A`~`E`) and hex color for an app category id
/// (`1..=21`), matching `category_rules.json`.
pub fn app_category_zone_and_color(app_category_id: u32) -> (&'static str, &'static str) {
    match app_category_id {
        1..=4 => ("A", "#D97706"),
        5..=8 => ("B", "#2563EB"),
        9..=12 => ("C", "#16A34A"),
        13..=16 => ("D", "#7C3AED"),
        17..=21 => ("E", "#DB2777"),
        _ => ("A", "#D97706"),
    }
}

const SUBJECT_WEIGHT: f32 = 3.5;
const TITLE_WEIGHT: f32 = 4.0;
const DESCRIPTION_WEIGHT: f32 = 2.5;
const TOC_WEIGHT: f32 = 2.0;
const KEYWORD_ACCEPT_SCORE: f32 = 2.5;
const KEYWORD_ACCEPT_MARGIN: f32 = 1.25;
const FOREIGN_RATIO_THRESHOLD: f32 = 0.80;
const FOREIGN_MIN_ALNUM_CHARS: usize = 4;
const FOREIGN_SAMPLE_CHARS: usize = 1000;
const TOC_MAX_ENTRIES: usize = 10;

/// Where a classification result came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClassificationSource {
    JournalRule,
    ForeignOriginalRule,
    KeywordRule,
    Semantic,
    Fallback,
}

impl ClassificationSource {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::JournalRule => "rule_journal",
            Self::ForeignOriginalRule => "rule_foreign_original",
            Self::KeywordRule => "rule_keyword",
            Self::Semantic => "semantic",
            Self::Fallback => "fallback",
        }
    }
}

impl std::fmt::Display for ClassificationSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Metadata gathered by the import pipeline before classification.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BookClassificationInput {
    pub title: String,
    pub author: String,
    pub publisher: String,
    pub description: String,
    /// `dc:subject` / subject tags, e.g. `"科幻;中国文学"`.
    pub subject: String,
    /// Table of contents entries (only the first 10 are scored).
    pub toc: Vec<String>,
    /// First ~1000 characters of body text used for language detection.
    pub text_sample: String,
}

impl BookClassificationInput {
    pub fn new(title: impl Into<String>, description: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            description: description.into(),
            ..Self::default()
        }
    }

    pub fn with_subject(mut self, subject: impl Into<String>) -> Self {
        self.subject = subject.into();
        self
    }

    pub fn with_toc(mut self, toc: Vec<String>) -> Self {
        self.toc = toc;
        self
    }

    pub fn with_text_sample(mut self, text_sample: impl Into<String>) -> Self {
        self.text_sample = text_sample.into();
        self
    }
}

/// Classification output consumed by the import layer.
#[derive(Debug, Clone, PartialEq)]
pub struct ClassificationResult {
    /// Model taxonomy category id in `0..=20` (see `PROTOTYPE_CATEGORY_NAMES`).
    pub category_id: usize,
    pub confidence: f32,
    pub source: ClassificationSource,
}

/// Two-stage classifier pipeline. It never keeps the ONNX session alive
/// between batches; callers may opt into `classify_incremental` for one import
/// batch and must call `release_semantic` when that batch ends.
pub struct BookClassifierPipeline {
    model_dir: Option<PathBuf>,
    semantic: Option<SemanticClassifier>,
}

impl std::fmt::Debug for BookClassifierPipeline {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BookClassifierPipeline")
            .field("model_dir", &self.model_dir)
            .field("semantic_loaded", &self.semantic.is_some())
            .finish()
    }
}

impl BookClassifierPipeline {
    /// Creates a pipeline; when `model_dir` is `None` or invalid, unresolved
    /// books fall back to the default category without panicking.
    pub fn new(model_dir: Option<PathBuf>) -> Self {
        Self {
            model_dir,
            semantic: None,
        }
    }

    pub fn model_dir(&self) -> Option<&Path> {
        self.model_dir.as_deref()
    }

    /// Classifies a batch: all rule funnel passes run first, then one lazily
    /// loaded ONNX session handles every unresolved book, then is dropped.
    pub fn classify_batch(&mut self, inputs: &[BookClassificationInput]) -> Vec<ClassificationResult> {
        let mut results: Vec<Option<ClassificationResult>> = vec![None; inputs.len()];
        let mut unresolved = Vec::new();
        for (index, input) in inputs.iter().enumerate() {
            match classify_rule_funnel(input) {
                Some(result) => results[index] = Some(result),
                None => unresolved.push(index),
            }
        }

        if !unresolved.is_empty() {
            // Take any previously loaded semantic classifier so that it is
            // always released at the end of the batch.
            let mut semantic = self.semantic.take();
            if semantic.is_none() {
                semantic = self.load_semantic();
            }
            for index in unresolved {
                let input = &inputs[index];
                let semantic_description = semantic_description(input);
                let result = match semantic.as_mut() {
                    Some(classifier) => match classifier.classify_fields(
                        &input.title,
                        &semantic_description,
                        Some(&input.subject),
                    ) {
                        Ok((category_id, cosine)) => ClassificationResult {
                            category_id,
                            confidence: cosine.max(0.0),
                            source: ClassificationSource::Semantic,
                        },
                        Err(error) => {
                            log::warn!(
                                "semantic classification failed for `{}`: {error}; using fallback",
                                input.title
                            );
                            fallback_result()
                        }
                    },
                    None => fallback_result(),
                };
                results[index] = Some(result);
            }
            drop(semantic);
        }

        results
            .into_iter()
            .map(|result| result.unwrap_or_else(fallback_result))
            .collect()
    }

    /// Classifies one book with the full rule funnel, lazily loading and
    /// releasing the model within the call.
    pub fn classify(&mut self, input: &BookClassificationInput) -> ClassificationResult {
        self.classify_batch(std::slice::from_ref(input))
            .into_iter()
            .next()
            .unwrap_or_else(fallback_result)
    }

    /// Classifies one book while keeping the ONNX session loaded for the next
    /// `classify_incremental` calls in the same import batch.
    pub fn classify_incremental(&mut self, input: &BookClassificationInput) -> ClassificationResult {
        if let Some(result) = classify_rule_funnel(input) {
            return result;
        }
        if self.semantic.is_none() {
            self.semantic = self.load_semantic();
        }
        let semantic_description = semantic_description(input);
        match self.semantic.as_mut() {
            Some(classifier) => match classifier.classify_fields(
                &input.title,
                &semantic_description,
                Some(&input.subject),
            ) {
                Ok((category_id, cosine)) => ClassificationResult {
                    category_id,
                    confidence: cosine.max(0.0),
                    source: ClassificationSource::Semantic,
                },
                Err(error) => {
                    log::warn!(
                        "semantic classification failed for `{}`: {error}; using fallback",
                        input.title
                    );
                    fallback_result()
                }
            },
            None => fallback_result(),
        }
    }

    /// Releases the lazily loaded ONNX model at the end of an import batch.
    pub fn release_semantic(&mut self) {
        self.semantic = None;
    }

    fn load_semantic(&self) -> Option<SemanticClassifier> {
        let Some(dir) = self.model_dir.as_deref() else {
            return None;
        };
        match SemanticClassifier::from_model_dir(dir) {
            Ok(classifier) => Some(classifier),
            Err(error) => {
                log::warn!(
                    "semantic model unavailable in `{}`: {error}; falling back to rule-only classification",
                    dir.display()
                );
                None
            }
        }
    }
}

impl Drop for BookClassifierPipeline {
    fn drop(&mut self) {
        self.semantic = None;
    }
}

fn semantic_description(input: &BookClassificationInput) -> String {
    let description = input.description.trim();
    let sample = input.text_sample.trim();
    if description.is_empty() {
        sample.to_owned()
    } else if sample.is_empty() {
        description.to_owned()
    } else {
        format!("{description}\n{sample}")
    }
}

fn fallback_result() -> ClassificationResult {
    ClassificationResult {
        category_id: CATEGORY_DEFAULT,
        confidence: 0.0,
        source: ClassificationSource::Fallback,
    }
}

/// Applies the deterministic rule funnel. Returns `None` when the book needs
/// semantic fallback.
pub fn classify_rule_funnel(input: &BookClassificationInput) -> Option<ClassificationResult> {
    if is_journal(input) {
        return Some(ClassificationResult {
            category_id: CATEGORY_JOURNAL,
            confidence: 1.0,
            source: ClassificationSource::JournalRule,
        });
    }

    if is_foreign_original(input) {
        if contains_language_learning_keyword(input) {
            return Some(ClassificationResult {
                category_id: CATEGORY_LANGUAGE_LEARNING,
                confidence: 0.98,
                source: ClassificationSource::ForeignOriginalRule,
            });
        }
        return Some(ClassificationResult {
            category_id: CATEGORY_FOREIGN_ORIGINAL,
            confidence: 0.98,
            source: ClassificationSource::ForeignOriginalRule,
        });
    }

    keyword_funnel(input)
}

fn journal_regex() -> &'static Regex {
    static REGEX: OnceLock<Regex> = OnceLock::new();
    REGEX.get_or_init(|| {
        Regex::new(
            r"(?i)(第\s*[0-9０-９一二三四五六七八九十百千零〇两]+\s*期|\bvol\.?\s*\d+|\bno\.?\s*\d+|issn\s*[:：]?\s*\d{4}[-－]?\d{3}[\dxX]|月刊|周刊|季刊|双月刊|半月刊|旬刊|杂志|期刊)",
        )
        .expect("journal regex must compile")
    })
}

fn is_journal(input: &BookClassificationInput) -> bool {
    let regex = journal_regex();
    let fields = [
        input.title.as_str(),
        input.subject.as_str(),
        input.publisher.as_str(),
        input.description.as_str(),
    ];
    fields.iter().any(|field| regex.is_match(field))
        || input
            .toc
            .iter()
            .any(|entry| regex.is_match(entry))
}

fn is_cjk_char(ch: char) -> bool {
    matches!(
        ch as u32,
        0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xF900..=0xFAFF
            | 0x3040..=0x30FF
            | 0xAC00..=0xD7AF
            | 0x20000..=0x2A6DF
    )
}

fn non_cjk_ratio(title: &str, sample: &str) -> (usize, f32) {
    let mut considered = 0_usize;
    let mut non_cjk = 0_usize;
    for ch in title.chars().chain(sample.chars().take(FOREIGN_SAMPLE_CHARS)) {
        if ch.is_alphanumeric() {
            considered += 1;
            if !is_cjk_char(ch) {
                non_cjk += 1;
            }
        }
    }
    if considered == 0 {
        return (0, 0.0);
    }
    (considered, non_cjk as f32 / considered as f32)
}

fn is_foreign_original(input: &BookClassificationInput) -> bool {
    let sample = if input.text_sample.trim().is_empty() {
        input.description.as_str()
    } else {
        input.text_sample.as_str()
    };
    let (considered, ratio) = non_cjk_ratio(&input.title, sample);
    considered >= FOREIGN_MIN_ALNUM_CHARS && ratio > FOREIGN_RATIO_THRESHOLD
}

const LANGUAGE_LEARNING_KEYWORDS: &[&str] = &[
    "词典",
    "字典",
    "教材",
    "课本",
    "雅思",
    "托福",
    "ielts",
    "toefl",
    "英语学习",
    "英语",
    "日语",
    "韩语",
    "语法",
    "词汇",
    "单词",
    "口语",
    "听力",
    "新概念",
    "language learning",
];

fn contains_language_learning_keyword(input: &BookClassificationInput) -> bool {
    let haystack = format!(
        "{} {} {} {}",
        input.title, input.subject, input.description, input.publisher
    )
    .to_lowercase();
    LANGUAGE_LEARNING_KEYWORDS
        .iter()
        .any(|keyword| haystack.contains(keyword))
}

struct CategoryKeywordRule {
    id: usize,
    keywords: &'static [&'static str],
}

const KEYWORD_RULES: &[CategoryKeywordRule] = &[
    CategoryKeywordRule {
        id: 0,
        keywords: &[
            "小说", "长篇", "短篇", "文学", "诗集", "诗歌", "散文", "戏剧", "剧本", "名著",
            "故事集", "三部曲", "现实主义", "魔幻现实主义", "推理小说", "科幻小说", "文学史",
        ],
    },
    CategoryKeywordRule {
        id: 1,
        keywords: &[
            "历史", "传记", "自传", "回忆录", "通史", "断代史", "史记", "资治通鉴", "王朝",
            "帝国", "文明史", "史料", "口述史", "人物传", "世界大战", "近代史", "古代史",
        ],
    },
    CategoryKeywordRule {
        id: 2,
        keywords: &[
            "哲学", "宗教", "伦理学", "逻辑学", "形而上学", "佛教", "基督教", "伊斯兰教",
            "道教", "思想史", "柏拉图", "康德", "黑格尔", "存在主义", "神学", "儒家思想",
        ],
    },
    CategoryKeywordRule {
        id: 3,
        keywords: &[
            "经济", "金融", "投资", "理财", "股票", "基金", "证券", "管理", "商业", "营销",
            "创业", "企业", "会计", "财务", "市场", "品牌", "领导力", "贸易", "经济学",
            "商业模式",
        ],
    },
    CategoryKeywordRule {
        id: 4,
        keywords: &[
            "法律", "法学", "宪法", "民法", "刑法", "诉讼法", "商法", "国际法", "司法",
            "律师", "法条", "合同", "知识产权", "法治", "司法制度", "法律实务",
        ],
    },
    CategoryKeywordRule {
        id: 5,
        keywords: &[
            "政治", "军事", "战争", "战略", "国际关系", "外交", "社会学", "社会", "政府",
            "政策", "民主", "制度", "国防", "兵器", "人类学", "传播学", "政治学",
        ],
    },
    CategoryKeywordRule {
        id: 6,
        keywords: &[
            "心理学", "心理", "认知", "情绪", "人格", "潜意识", "心理咨询", "精神分析",
            "行为经济学", "发展心理学", "焦虑", "抑郁", "社会心理学",
        ],
    },
    CategoryKeywordRule {
        id: 7,
        keywords: &[
            "计算机", "编程", "程序", "算法", "数据结构", "操作系统", "网络", "互联网",
            "人工智能", "机器学习", "深度学习", "数据库", "软件", "代码", "python", "java",
            "rust", "前端", "后端", "网络安全", "程序员", "云计算",
        ],
    },
    CategoryKeywordRule {
        id: 8,
        keywords: &[
            "科学", "物理", "化学", "生物", "数学", "天文", "地理", "地质", "生态", "进化",
            "科普", "量子", "相对论", "宇宙", "基因", "自然科学", "物种起源", "生物学",
        ],
    },
    CategoryKeywordRule {
        id: 9,
        keywords: &[
            "医学", "临床", "药学", "中医", "营养", "养生", "疾病", "治疗", "健康", "解剖",
            "护理", "运动康复", "睡眠", "药理学", "内科学", "外科学",
        ],
    },
    CategoryKeywordRule {
        id: 10,
        keywords: &[
            "工程", "机械", "电子", "通信", "电路", "信号", "土木", "建筑", "材料", "制造",
            "自动化", "控制", "能源", "电气", "冶金", "航空航天", "工程技术", "结构设计",
        ],
    },
    CategoryKeywordRule {
        id: 11,
        keywords: &[
            "生活", "美食", "烹饪", "食谱", "旅游", "旅行", "家居", "园艺", "手工", "时尚",
            "穿搭", "健身", "瑜伽", "宠物", "收纳", "咖啡", "料理", "居家",
        ],
    },
    CategoryKeywordRule {
        id: 12,
        keywords: &[
            "艺术", "绘画", "设计", "摄影", "音乐", "建筑艺术", "工业设计", "平面设计", "ui",
            "电影", "戏剧艺术", "书法", "篆刻", "色彩", "美术", "雕塑", "视觉设计",
        ],
    },
    CategoryKeywordRule {
        id: 13,
        keywords: &[
            "动漫", "漫画", "绘本", "动画", "轻小说", "二次元", "手绘", "幽默", "笑话",
            "冷笑话", "搞笑", "连环画", "同人", "日本漫画",
        ],
    },
    CategoryKeywordRule {
        id: 14,
        keywords: &[
            "英语", "日语", "韩语", "法语", "德语", "西班牙语", "词汇", "语法", "口语", "听力",
            "阅读", "写作", "翻译", "雅思", "托福", "四级", "六级", "词典", "字典", "教材",
            "新概念", "语言学习", "发音", "音标",
        ],
    },
    CategoryKeywordRule {
        id: 15,
        keywords: &[
            "教育", "教学", "课程", "教辅", "高考", "中考", "考研", "公务员", "教师资格",
            "习题", "练习册", "试卷", "辅导", "学习方法", "家庭教育", "升学", "应试",
        ],
    },
    CategoryKeywordRule {
        id: 16,
        keywords: &[
            "儿童", "童书", "童话", "寓言", "拼音", "亲子", "宝宝", "绘本故事", "少儿",
            "青少年", "校园", "成长小说", "睡前故事", "儿童文学",
        ],
    },
    CategoryKeywordRule {
        id: 17,
        keywords: &[
            "古籍", "国学", "儒家", "道家", "诸子百家", "论语", "易经", "诗经", "唐诗",
            "宋词", "元曲", "四大名著", "红楼梦", "西游记", "三国演义", "水浒传", "史记",
            "古文", "文言文", "传统文化", "线装",
        ],
    },
    CategoryKeywordRule {
        id: 18,
        keywords: &[
            "成功", "励志", "自我管理", "时间管理", "效率", "习惯", "思维方式", "认知升级",
            "学习力", "自律", "目标", "职业规划", "沟通", "演讲", "财富自由", "个人成长",
            "人生哲学",
        ],
    },
    CategoryKeywordRule {
        id: 19,
        keywords: &[
            "english", "original", "paperback", "hardcover", "novel", "fiction", "non-fiction",
            "bestseller", "biography", "science", "technology", "philosophy", "history",
            "psychology", "business",
        ],
    },
    CategoryKeywordRule {
        id: 20,
        keywords: &[
            "杂志", "期刊", "月刊", "周刊", "季刊", "双月刊", "旬刊", "特刊", "专栏", "合集",
            "文摘", "精选", "年度", "issue", "magazine", "journal",
        ],
    },
];

fn keyword_funnel(input: &BookClassificationInput) -> Option<ClassificationResult> {
    let subject = input.subject.to_lowercase();
    let title = input.title.to_lowercase();
    let description = input.description.to_lowercase();
    let toc: Vec<String> = input
        .toc
        .iter()
        .take(TOC_MAX_ENTRIES)
        .map(|entry| entry.to_lowercase())
        .collect();

    let mut best_index = 0_usize;
    let mut best_score = 0.0_f32;
    let mut second_score = 0.0_f32;
    for (index, rule) in KEYWORD_RULES.iter().enumerate() {
        let mut score = 0.0_f32;
        for keyword in rule.keywords {
            if !subject.is_empty() && subject.contains(keyword) {
                score += SUBJECT_WEIGHT;
            }
            if !title.is_empty() && title.contains(keyword) {
                score += TITLE_WEIGHT;
            }
            if !description.is_empty() && description.contains(keyword) {
                score += DESCRIPTION_WEIGHT;
            }
            if toc.iter().any(|entry| entry.contains(keyword)) {
                score += TOC_WEIGHT;
            }
        }
        if score > best_score {
            second_score = best_score;
            best_score = score;
            best_index = index;
        } else if score > second_score {
            second_score = score;
        }
    }

    if best_score < KEYWORD_ACCEPT_SCORE
        || best_score - second_score < KEYWORD_ACCEPT_MARGIN
        || (second_score > 0.0 && best_score < second_score * 1.15)
    {
        return None;
    }

    let confidence = (best_score / (best_score + second_score).max(1.0e-6)).clamp(0.0, 1.0);
    Some(ClassificationResult {
        category_id: KEYWORD_RULES[best_index].id,
        confidence,
        source: ClassificationSource::KeywordRule,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model_dir() -> Option<PathBuf> {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("..")
            .join("assets")
            .join("models");
        if dir.join(MODEL_FILE_NAME).is_file() && dir.join(TOKENIZER_FILE_NAME).is_file() {
            Some(dir)
        } else {
            None
        }
    }

    #[test]
    fn model_taxonomy_maps_to_valid_app_categories_and_zones() {
        for model_id in 0..CLASSIFIER_CATEGORY_COUNT {
            let app_id = model_category_to_app_category(model_id);
            assert!((1..=APP_CATEGORY_COUNT as u32).contains(&app_id));
            let (zone, color) = app_category_zone_and_color(app_id);
            assert!(matches!(zone, "A" | "B" | "C" | "D" | "E"));
            assert!(color.starts_with('#') && color.len() == 7);
        }
        assert_eq!(model_category_to_app_category(CATEGORY_JOURNAL), 7);
        assert_eq!(model_category_to_app_category(CATEGORY_FOREIGN_ORIGINAL), 4);
        assert_eq!(model_category_to_app_category(CATEGORY_LANGUAGE_LEARNING), 4);
        assert_eq!(model_category_to_app_category(CATEGORY_DEFAULT), 1);
        assert_eq!(app_category_zone_and_color(1), ("A", "#D97706"));
        assert_eq!(app_category_zone_and_color(13), ("D", "#7C3AED"));
        assert_eq!(app_category_zone_and_color(21), ("E", "#DB2777"));
    }

    #[test]
    fn journal_rule_intercepts_issue_and_volume_patterns() {
        let inputs = [
            BookClassificationInput::new("读者 2024年第12期", ""),
            BookClassificationInput::new("Nature Vol. 620", ""),
            BookClassificationInput::new("Monthly No. 8", ""),
            BookClassificationInput::new("Computer World", "ISSN 1234-5678 周刊"),
            BookClassificationInput::new("城市画报", "一本面向年轻人的双月刊"),
        ];
        for input in inputs {
            let result = classify_rule_funnel(&input).expect("rule hit");
            assert_eq!(result.category_id, CATEGORY_JOURNAL, "input={input:?}");
            assert_eq!(result.source, ClassificationSource::JournalRule);
        }
    }

    #[test]
    fn foreign_original_rule_intercepts_english_books() {
        let input = BookClassificationInput {
            title: "The Great Gatsby".to_owned(),
            description: "A classic novel of the Jazz Age by F. Scott Fitzgerald.".to_owned(),
            ..BookClassificationInput::default()
        };
        let result = classify_rule_funnel(&input).expect("rule hit");
        assert_eq!(result.category_id, CATEGORY_FOREIGN_ORIGINAL);
        assert_eq!(result.source, ClassificationSource::ForeignOriginalRule);
    }

    #[test]
    fn foreign_language_learning_material_routes_to_language_learning() {
        let input = BookClassificationInput {
            title: "Cambridge IELTS 18 Academic".to_owned(),
            description: "IELTS test preparation with listening and reading practice tests."
                .to_owned(),
            ..BookClassificationInput::default()
        };
        let result = classify_rule_funnel(&input).expect("rule hit");
        assert_eq!(result.category_id, CATEGORY_LANGUAGE_LEARNING);
        assert_eq!(result.source, ClassificationSource::ForeignOriginalRule);
    }

    #[test]
    fn keyword_funnel_scores_weighted_fields_and_requires_margin() {
        let input = BookClassificationInput {
            title: "Rust 编程：从入门到实践".to_owned(),
            description: "系统讲解 Rust 语言与系统编程，并介绍算法与数据结构。".to_owned(),
            subject: "计算机;程序设计".to_owned(),
            toc: vec!["第一章 程序结构".to_owned(), "第二章 算法基础".to_owned()],
            ..BookClassificationInput::default()
        };
        let result = classify_rule_funnel(&input).expect("keyword hit");
        assert_eq!(result.category_id, 7);
        assert_eq!(result.source, ClassificationSource::KeywordRule);
        assert!(result.confidence > 0.5);

        let ambiguous = BookClassificationInput {
            title: "历史与哲学".to_owned(),
            description: "一本关于历史与哲学的随笔".to_owned(),
            ..BookClassificationInput::default()
        };
        assert!(
            classify_rule_funnel(&ambiguous).is_none(),
            "low-margin input must defer to semantic fallback"
        );
    }

    #[test]
    fn unresolved_input_falls_back_without_model_and_never_panics() {
        let mut pipeline = BookClassifierPipeline::new(None);
        let input = BookClassificationInput::new("三体", "地球文明与三体文明的科幻史诗。");
        let result = pipeline.classify(&input);
        assert_eq!(result.source, ClassificationSource::Fallback);
        assert_eq!(result.category_id, CATEGORY_DEFAULT);
        assert_eq!(result.confidence, 0.0);

        let mut missing = BookClassifierPipeline::new(Some(PathBuf::from("Z:/no/such/models")));
        let result = missing.classify(&input);
        assert_eq!(result.source, ClassificationSource::Fallback);
    }

    #[test]
    fn batch_pipeline_runs_rules_first_then_lazy_semantic_and_drops_it() {
        let Some(dir) = model_dir() else {
            eprintln!("skipping semantic batch test: model assets are not present");
            return;
        };
        let _guard = crate::classifier::semantic::MODEL_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        assert_eq!(active_semantic_classifiers(), 0);
        let mut pipeline = BookClassifierPipeline::new(Some(dir));
        let inputs = vec![
            BookClassificationInput::new("读者 2024年第12期", "周刊"),
            BookClassificationInput::new(
                "三体",
                "一部让人欲罢不能的畅销作品，讲述叶文洁、汪淼、史强、罗辑、章北海的故事。",
            ),
            BookClassificationInput::new(
                "原则",
                "瑞·达利欧分享了自己在数十年中积累的决策准则与反思记录。",
            ),
        ];
        assert_eq!(active_semantic_classifiers(), 0, "model must load lazily");
        let results = pipeline.classify_batch(&inputs);
        assert_eq!(results.len(), 3);
        assert_eq!(results[0].category_id, CATEGORY_JOURNAL);
        assert_eq!(results[0].source, ClassificationSource::JournalRule);
        assert_eq!(results[1].source, ClassificationSource::Semantic);
        assert_eq!(results[1].category_id, 0);
        assert_eq!(results[2].source, ClassificationSource::Semantic);
        assert_eq!(results[2].category_id, 18);
        assert_eq!(
            active_semantic_classifiers(),
            0,
            "model memory must be released when the batch finishes"
        );
    }
}

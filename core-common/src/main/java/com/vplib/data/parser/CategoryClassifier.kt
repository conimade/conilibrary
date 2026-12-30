package com.vplib.data.parser

import android.content.Context
import org.json.JSONArray
import org.json.JSONObject
import java.util.Locale

/** A~E spatial colour zone definition. */
data class ZoneRule(
    val code: String,
    val name: String,
    val colorHex: String,
)

/** One of the 21 fixed book categories with its weighted classification rules. */
data class CategoryRule(
    val id: Int,
    val name: String,
    val zone: String,
    val colorHex: String,
    val titleKeywords: List<String>,
    val authorKeywords: List<String>,
    val publisherKeywords: List<String>,
    val descriptionKeywords: List<String>,
    val clcPrefixes: List<String>,
)

/** Metadata used for automatic classification (all fields optional). */
data class BookClassificationInput(
    val title: String = "",
    val author: String = "",
    val publisher: String = "",
    val description: String = "",
    val clcCode: String = "",
)

/** Result of classifying a book, including audit signals for tests/debugging. */
data class CategoryClassification(
    val categoryId: Int,
    val categoryName: String,
    val zone: String,
    val colorHex: String,
    val score: Double,
    val matchedSignals: List<String>,
    val isManualOverride: Boolean,
    val isFallback: Boolean,
)

/**
 * Rule engine that maps ebook metadata to the fixed 21 categories.
 *
 * Rules live in assets/category_rules.json and combine weighted title, author,
 * publisher and description keywords with Chinese Library Classification (CLC)
 * prefix matching. Unknown books fall back to the configured default category
 * ("文学与小说") and callers can override the result manually.
 */
class CategoryClassifier private constructor(
    val zones: Map<String, ZoneRule>,
    val categories: List<CategoryRule>,
    val defaultCategoryId: Int,
) {
    private val rulesById: Map<Int, CategoryRule> = categories.associateBy { it.id }
    private val defaultRule: CategoryRule = requireNotNull(rulesById[defaultCategoryId])

    fun category(categoryId: Int): CategoryRule? = rulesById[categoryId]

    fun zoneOf(categoryId: Int): ZoneRule? = rulesById[categoryId]?.let { zones[it.zone] }

    fun zone(zoneCode: String): ZoneRule? = zones[zoneCode.uppercase(Locale.ROOT)]

    fun categoryByName(name: String): CategoryRule? =
        categories.firstOrNull { it.name == name.trim() }

    /**
     * Classifies [input]. A non-null [manualCategoryId] always wins and marks
     * the result as a manual override, implementing user-driven re-shelving.
     */
    fun classify(
        input: BookClassificationInput,
        manualCategoryId: Int? = null,
    ): CategoryClassification {
        if (manualCategoryId != null) {
            return manualCategory(manualCategoryId)
                ?: throw IllegalArgumentException("Unknown manual category id: $manualCategoryId")
        }

        val title = input.title.lowercase(Locale.ROOT)
        val author = input.author.lowercase(Locale.ROOT)
        val publisher = input.publisher.lowercase(Locale.ROOT)
        val description = input.description.lowercase(Locale.ROOT)
        val clc = normalizeClc(input.clcCode)

        var best: ScoredRule? = null
        for (rule in categories) {
            val scored = scoreRule(rule, title, author, publisher, description, clc)
            if (scored.score <= 0.0) continue
            if (best == null || isBetter(scored, best)) {
                best = scored
            }
        }

        if (best == null) {
            return defaultRule.toClassification(
                score = 0.0,
                matchedSignals = emptyList(),
                isManualOverride = false,
                isFallback = true,
            )
        }
        return best.rule.toClassification(
            score = best.score,
            matchedSignals = best.signals,
            isManualOverride = false,
            isFallback = false,
        )
    }

    /** Explicit manual adjustment helper used by detail-page category edits. */
    fun manualCategory(categoryId: Int): CategoryClassification? =
        rulesById[categoryId]?.toClassification(
            score = 0.0,
            matchedSignals = listOf("manual:$categoryId"),
            isManualOverride = true,
            isFallback = false,
        )

    private data class ScoredRule(
        val rule: CategoryRule,
        val score: Double,
        val signals: List<String>,
    )

    private fun scoreRule(
        rule: CategoryRule,
        title: String,
        author: String,
        publisher: String,
        description: String,
        clc: String,
    ): ScoredRule {
        var score = 0.0
        val signals = ArrayList<String>()

        fun scoreField(fieldName: String, text: String, weight: Double, keywords: List<String>) {
            if (text.isEmpty() || keywords.isEmpty()) return
            for (keyword in matchedKeywords(text, keywords)) {
                score += weight
                signals.add("$fieldName:$keyword")
            }
        }

        scoreField("title", title, TITLE_WEIGHT, rule.titleKeywords)
        scoreField("author", author, AUTHOR_WEIGHT, rule.authorKeywords)
        scoreField("publisher", publisher, PUBLISHER_WEIGHT, rule.publisherKeywords)
        scoreField("description", description, DESCRIPTION_WEIGHT, rule.descriptionKeywords)

        if (clc.isNotEmpty()) {
            val clcMatch = rule.clcPrefixes
                .filter { prefix -> prefix.isNotEmpty() && clc.startsWith(prefix) }
                .maxByOrNull { it.length }
            if (clcMatch != null) {
                score += CLC_BASE_WEIGHT + CLC_EXTRA_WEIGHT * (clcMatch.length - 1)
                signals.add("clc:$clcMatch")
            }
        }
        return ScoredRule(rule, score, signals)
    }

    private fun matchedKeywords(text: String, keywords: List<String>): List<String> {
        val matched = ArrayList<String>()
        for (keyword in keywords.sortedByDescending { it.length }) {
            if (keyword.isNotEmpty() && text.contains(keyword) && matched.none { it.contains(keyword) }) {
                matched.add(keyword)
            }
        }
        return matched
    }

    private fun isBetter(candidate: ScoredRule, current: ScoredRule): Boolean {
        if (candidate.score > current.score + SCORE_EPSILON) return true
        if (candidate.score < current.score - SCORE_EPSILON) return false
        if (candidate.signals.size != current.signals.size) {
            return candidate.signals.size > current.signals.size
        }
        return candidate.rule.id < current.rule.id
    }

    private fun CategoryRule.toClassification(
        score: Double,
        matchedSignals: List<String>,
        isManualOverride: Boolean,
        isFallback: Boolean,
    ): CategoryClassification = CategoryClassification(
        categoryId = id,
        categoryName = name,
        zone = zone,
        colorHex = colorHex,
        score = score,
        matchedSignals = matchedSignals,
        isManualOverride = isManualOverride,
        isFallback = isFallback,
    )

    companion object {
        const val ASSET_FILE_NAME: String = "category_rules.json"
        const val CATEGORY_COUNT: Int = 21
        const val ZONE_COUNT: Int = 5
        const val UNKNOWN_FALLBACK_CATEGORY_ID: Int = 1

        private const val TITLE_WEIGHT = 5.0
        private const val AUTHOR_WEIGHT = 3.0
        private const val PUBLISHER_WEIGHT = 3.5
        private const val DESCRIPTION_WEIGHT = 1.25
        private const val CLC_BASE_WEIGHT = 6.0
        private const val CLC_EXTRA_WEIGHT = 2.0
        private const val SCORE_EPSILON = 1.0e-9

        fun fromJson(json: String): CategoryClassifier = parseRules(json)

        fun fromAssets(context: Context): CategoryClassifier {
            val json = context.assets.open(ASSET_FILE_NAME)
                .bufferedReader(Charsets.UTF_8)
                .use { it.readText() }
            return parseRules(json)
        }

        private fun parseRules(json: String): CategoryClassifier {
            val root = try {
                JSONObject(json)
            } catch (error: Exception) {
                throw IllegalArgumentException("Invalid category rules JSON", error)
            }
            require(root.optInt("version", 0) == 1) { "Unsupported category rules version" }

            val zonesObject = root.getJSONObject("zones")
            val zones = LinkedHashMap<String, ZoneRule>()
            val zoneKeys = zonesObject.keys()
            while (zoneKeys.hasNext()) {
                val code = zoneKeys.next().trim().uppercase(Locale.ROOT)
                val obj = zonesObject.getJSONObject(code)
                val colorHex = obj.getString("color_hex").trim().uppercase(Locale.ROOT)
                require(HEX_COLOR.matches(colorHex)) { "Invalid zone color: $colorHex" }
                zones[code] = ZoneRule(
                    code = code,
                    name = obj.getString("name").trim().also { require(it.isNotEmpty()) },
                    colorHex = colorHex,
                )
            }
            val expectedZones = setOf("A", "B", "C", "D", "E")
            require(zones.size == ZONE_COUNT && zones.keys == expectedZones) {
                "Expected exactly zones A~E"
            }

            val array = root.getJSONArray("categories")
            require(array.length() == CATEGORY_COUNT) {
                "Expected exactly $CATEGORY_COUNT categories"
            }
            val categories = ArrayList<CategoryRule>(CATEGORY_COUNT)
            val seenIds = HashSet<Int>()
            val seenNames = HashSet<String>()
            for (index in 0 until array.length()) {
                val obj = array.getJSONObject(index)
                val id = obj.getInt("id")
                require(id in 1..CATEGORY_COUNT) { "Category id out of range: $id" }
                require(seenIds.add(id)) { "Duplicate category id: $id" }
                val name = obj.getString("name").trim()
                require(name.isNotEmpty() && seenNames.add(name)) { "Invalid or duplicate category name: $name" }
                val zoneCode = obj.getString("zone").trim().uppercase(Locale.ROOT)
                val zoneRule = zones[zoneCode]
                    ?: throw IllegalArgumentException("Unknown zone $zoneCode for category $id")
                val colorHex = obj.getString("color_hex").trim().uppercase(Locale.ROOT)
                require(colorHex.equals(zoneRule.colorHex, ignoreCase = true)) {
                    "Category $id color $colorHex does not match zone $zoneCode color ${zoneRule.colorHex}"
                }
                categories.add(
                    CategoryRule(
                        id = id,
                        name = name,
                        zone = zoneCode,
                        colorHex = colorHex,
                        titleKeywords = parseKeywords(obj, "title_keywords"),
                        authorKeywords = parseKeywords(obj, "author_keywords"),
                        publisherKeywords = parseKeywords(obj, "publisher_keywords"),
                        descriptionKeywords = parseKeywords(obj, "description_keywords"),
                        clcPrefixes = parseClcPrefixes(obj),
                    ),
                )
            }
            require(seenIds == (1..CATEGORY_COUNT).toSet()) {
                "Category ids must cover 1..$CATEGORY_COUNT"
            }
            val sorted = categories.sortedBy { it.id }
            val defaultId = root.optInt("default_category_id", UNKNOWN_FALLBACK_CATEGORY_ID)
            require(sorted.any { it.id == defaultId }) {
                "Unknown default_category_id: $defaultId"
            }
            return CategoryClassifier(
                zones = zones.toMap(),
                categories = sorted,
                defaultCategoryId = defaultId,
            )
        }

        private fun parseKeywords(obj: JSONObject, key: String): List<String> {
            val array = obj.optJSONArray(key) ?: JSONArray()
            val keywords = LinkedHashSet<String>()
            for (index in 0 until array.length()) {
                val keyword = array.getString(index).trim().lowercase(Locale.ROOT)
                if (keyword.isNotEmpty()) keywords.add(keyword)
            }
            return keywords.toList()
        }

        private fun parseClcPrefixes(obj: JSONObject): List<String> {
            val array = obj.optJSONArray("clc_prefixes") ?: JSONArray()
            val prefixes = LinkedHashSet<String>()
            for (index in 0 until array.length()) {
                val prefix = array.getString(index).trim().uppercase(Locale.ROOT)
                if (prefix.isNotEmpty()) prefixes.add(prefix)
            }
            return prefixes.toList()
        }

        private fun normalizeClc(code: String): String =
            code.uppercase(Locale.ROOT).filter { it.isLetterOrDigit() }

        private val HEX_COLOR = Regex("^#[0-9A-F]{6}$")
    }
}

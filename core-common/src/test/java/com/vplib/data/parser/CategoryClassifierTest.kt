package com.vplib.data.parser

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import androidx.test.core.app.ApplicationProvider
import java.io.File
import java.util.Locale

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35])
class CategoryClassifierTest {
    private val classifier: CategoryClassifier by lazy {
        CategoryClassifier.fromJson(loadRulesJson())
    }

    @Test
    fun packagedAssetRulesLoadThroughAndroidAssets() {
        val fromAssets = CategoryClassifier.fromAssets(
            ApplicationProvider.getApplicationContext(),
        )
        assertEquals(21, fromAssets.categories.size)
        assertEquals(classifier.zones, fromAssets.zones)
        assertEquals(
            13,
            fromAssets.classify(BookClassificationInput(title = "Python编程")).categoryId,
        )
    }

    @Test
    fun rulesContainAll21CategoriesAndZoneColorContract() {
        assertEquals(21, classifier.categories.size)
        assertEquals((1..21).toList(), classifier.categories.map { it.id })
        assertEquals(setOf("A", "B", "C", "D", "E"), classifier.zones.keys)

        val expectedZones = mapOf(
            "A" to "#D97706",
            "B" to "#2563EB",
            "C" to "#16A34A",
            "D" to "#7C3AED",
            "E" to "#DB2777",
        )
        for ((code, color) in expectedZones) {
            val zone = classifier.zone(code)
            assertNotNull("missing zone $code", zone)
            assertEquals(color, zone!!.colorHex)
            assertTrue(zone.name.isNotBlank())
        }

        val expectedCategories = listOf(
            Triple(1, "文学与小说", "A"),
            Triple(2, "历史与传记", "A"),
            Triple(3, "哲学与宗教", "A"),
            Triple(4, "语言与文字", "A"),
            Triple(5, "政治与法律", "B"),
            Triple(6, "经济与管理", "B"),
            Triple(7, "社会与教育", "B"),
            Triple(8, "军事与国防", "B"),
            Triple(9, "数学与物理", "C"),
            Triple(10, "化学与材料", "C"),
            Triple(11, "生物与生命", "C"),
            Triple(12, "天文与地球", "C"),
            Triple(13, "计算机与互联网", "D"),
            Triple(14, "电子与通信", "D"),
            Triple(15, "机械与制造", "D"),
            Triple(16, "建筑与家居", "D"),
            Triple(17, "医学与健康", "E"),
            Triple(18, "心理与成长", "E"),
            Triple(19, "艺术与设计", "E"),
            Triple(20, "生活与休闲", "E"),
            Triple(21, "少儿与绘本", "E"),
        )
        assertEquals(21, expectedCategories.size)
        for ((id, name, zoneCode) in expectedCategories) {
            val rule = classifier.category(id)
            assertNotNull("missing category $id", rule)
            assertEquals(name, rule!!.name)
            assertEquals(zoneCode, rule.zone)
            assertEquals(expectedZones.getValue(zoneCode), rule.colorHex)
            assertEquals(rule, classifier.categoryByName(name))
            assertEquals(zoneCode, classifier.zoneOf(id)?.code)
        }
        assertNull(classifier.category(0))
        assertNull(classifier.category(22))
        assertNull(classifier.zoneOf(99))
        assertNull(classifier.categoryByName("不存在的分类"))
        assertEquals("A", classifier.zone("a")?.code)
    }

    @Test
    fun twentyOneTypicalBooksClassifyWith100PercentAccuracy() {
        data class Sample(val expectedId: Int, val input: BookClassificationInput)

        val samples = listOf(
            Sample(
                1,
                BookClassificationInput(
                    title = "活着",
                    author = "余华",
                    publisher = "作家出版社",
                    description = "讲述普通人在时代变迁中命运的长篇小说。",
                    clcCode = "I247.57",
                ),
            ),
            Sample(
                2,
                BookClassificationInput(
                    title = "史记",
                    author = "司马迁",
                    publisher = "中华书局",
                    description = "中国第一部纪传体通史，记载从上古到汉武帝时期的历史。",
                    clcCode = "K204.2",
                ),
            ),
            Sample(
                3,
                BookClassificationInput(
                    title = "论语译注",
                    author = "孔子",
                    publisher = "中华书局",
                    description = "儒家经典，记录孔子及其弟子的哲学思想与伦理观念。",
                    clcCode = "B222.2",
                ),
            ),
            Sample(
                4,
                BookClassificationInput(
                    title = "现代汉语语法研究",
                    author = "王力",
                    publisher = "商务印书馆",
                    description = "系统讲解汉语语法、词汇与语言学习方法。",
                    clcCode = "H146",
                ),
            ),
            Sample(
                5,
                BookClassificationInput(
                    title = "宪法学导论",
                    author = "张千帆",
                    publisher = "法律出版社",
                    description = "介绍宪法、法治与公民权利的基本法学理论。",
                    clcCode = "D921",
                ),
            ),
            Sample(
                6,
                BookClassificationInput(
                    title = "经济学原理",
                    author = "曼昆",
                    publisher = "中国人民大学出版社",
                    description = "涵盖宏观与微观经济学、市场与货币的基础教材。",
                    clcCode = "F0",
                ),
            ),
            Sample(
                7,
                BookClassificationInput(
                    title = "乡土中国",
                    author = "费孝通",
                    publisher = "生活·读书·新知三联书店",
                    description = "社会学经典，分析中国基层社会结构与文化。",
                    clcCode = "C912.82",
                ),
            ),
            Sample(
                8,
                BookClassificationInput(
                    title = "孙子兵法",
                    author = "孙子",
                    publisher = "中华书局",
                    description = "古代军事经典，阐述战争战略与战术思想。",
                    clcCode = "E892.25",
                ),
            ),
            Sample(
                9,
                BookClassificationInput(
                    title = "高等数学",
                    author = "同济大学数学系",
                    publisher = "高等教育出版社",
                    description = "讲解函数、极限、微积分、线性代数与概率统计基础。",
                    clcCode = "O13",
                ),
            ),
            Sample(
                10,
                BookClassificationInput(
                    title = "无机化学",
                    author = "武汉大学化学系",
                    publisher = "高等教育出版社",
                    description = "研究元素、化合物、化学反应与无机材料的基础化学教材。",
                    clcCode = "O61",
                ),
            ),
            Sample(
                11,
                BookClassificationInput(
                    title = "物种起源",
                    author = "达尔文",
                    publisher = "商务印书馆",
                    description = "阐述生物进化、自然选择与生命演化的生物学经典。",
                    clcCode = "Q111.2",
                ),
            ),
            Sample(
                12,
                BookClassificationInput(
                    title = "宇宙",
                    author = "卡尔·萨根",
                    publisher = "广西科学技术出版社",
                    description = "介绍宇宙演化、星系、恒星与行星的天文科普名著。",
                    clcCode = "P159-49",
                ),
            ),
            Sample(
                13,
                BookClassificationInput(
                    title = "Python编程：从入门到实践",
                    author = "埃里克·马瑟斯",
                    publisher = "人民邮电出版社",
                    description = "面向初学者的Python程序设计教材，讲解编程、数据结构与项目开发。",
                    clcCode = "TP311.56",
                ),
            ),
            Sample(
                14,
                BookClassificationInput(
                    title = "通信原理",
                    author = "樊昌信",
                    publisher = "国防工业出版社",
                    description = "系统介绍模拟与数字通信、信号调制、无线传输与通信系统。",
                    clcCode = "TN911",
                ),
            ),
            Sample(
                15,
                BookClassificationInput(
                    title = "机械设计基础",
                    author = "杨可桢",
                    publisher = "高等教育出版社",
                    description = "讲解机械零件、机构设计、制造工艺与工程应用。",
                    clcCode = "TH122",
                ),
            ),
            Sample(
                16,
                BookClassificationInput(
                    title = "中国建筑史",
                    author = "梁思成",
                    publisher = "百花文艺出版社",
                    description = "梳理中国古代建筑结构、城市规划与建筑艺术风格。",
                    clcCode = "TU-092",
                ),
            ),
            Sample(
                17,
                BookClassificationInput(
                    title = "内科学",
                    author = "葛均波",
                    publisher = "人民卫生出版社",
                    description = "系统讲解临床常见疾病的诊断、治疗与预防医学知识。",
                    clcCode = "R5",
                ),
            ),
            Sample(
                18,
                BookClassificationInput(
                    title = "被讨厌的勇气",
                    author = "岸见一郎",
                    publisher = "机械工业出版社",
                    description = "以对话形式讲解阿德勒心理学，帮助读者实现自我成长与情绪疗愈。",
                    clcCode = "B84-49",
                ),
            ),
            Sample(
                19,
                BookClassificationInput(
                    title = "艺术的故事",
                    author = "贡布里希",
                    publisher = "广西美术出版社",
                    description = "讲述西方艺术史、绘画、雕塑与审美风格的经典著作。",
                    clcCode = "J110.9",
                ),
            ),
            Sample(
                20,
                BookClassificationInput(
                    title = "家常菜谱大全",
                    author = "美食生活工作室",
                    publisher = "中国轻工业出版社",
                    description = "收录家常菜烹饪方法、烘焙技巧与日常饮食生活指南。",
                    clcCode = "TS972.1",
                ),
            ),
            Sample(
                21,
                BookClassificationInput(
                    title = "猜猜我有多爱你",
                    author = "山姆·麦克布雷尼",
                    publisher = "明天出版社",
                    description = "适合亲子共读的儿童绘本，讲述小兔子和兔妈妈之间的温暖故事。",
                    clcCode = "I562.85",
                ),
            ),
        )

        assertEquals(21, samples.size)
        var correct = 0
        val mismatches = ArrayList<String>()
        for (sample in samples) {
            val result = classifier.classify(sample.input)
            assertEquals(sample.input.title, sample.expectedId, result.categoryId)
            assertFalse("${sample.input.title} unexpectedly fell back", result.isFallback)
            assertFalse(result.isManualOverride)
            assertTrue(result.matchedSignals.isNotEmpty())
            if (result.categoryId == sample.expectedId) {
                correct++
            } else {
                mismatches.add("${sample.input.title}: expected=${sample.expectedId} actual=${result.categoryId}")
            }
        }
        assertEquals(0, mismatches.size)
        assertEquals(21, correct)
        assertEquals(100.0, correct * 100.0 / samples.size, 0.0)
    }

    @Test
    fun keywordWeightsAndClcPrefixesWorkWithoutOtherSignals() {
        assertEquals(
            7,
            classifier.classify(BookClassificationInput(author = "费孝通")).categoryId,
        )
        assertEquals(
            17,
            classifier.classify(BookClassificationInput(publisher = "人民卫生出版社")).categoryId,
        )
        assertEquals(
            11,
            classifier.classify(
                BookClassificationInput(description = "介绍植物细胞、基因遗传与生物进化。"),
            ).categoryId,
        )
        assertEquals(
            13,
            classifier.classify(BookClassificationInput(title = "人工智能算法导论")).categoryId,
        )
        assertEquals(
            20,
            classifier.classify(
                BookClassificationInput(
                    title = "周末旅行",
                    description = "分享各地美食、咖啡与休闲旅行攻略。",
                ),
            ).categoryId,
        )

        // Longer CLC prefixes override their shorter parents deterministically.
        assertEquals(18, classifier.classify(BookClassificationInput(clcCode = "B84-49")).categoryId)
        assertEquals(21, classifier.classify(BookClassificationInput(clcCode = "I287.7")).categoryId)
        assertEquals(9, classifier.classify(BookClassificationInput(clcCode = "o4-49")).categoryId)
        assertEquals(13, classifier.classify(BookClassificationInput(clcCode = "TP 311.13")).categoryId)

        val result = classifier.classify(BookClassificationInput(title = "Python编程"))
        assertEquals(13, result.categoryId)
        assertTrue(result.score > 0.0)
        assertTrue(result.matchedSignals.any { it == "title:python" })
    }

    @Test
    fun unknownBookFallsBackToDefaultCategory() {
        val result = classifier.classify(
            BookClassificationInput(
                title = "无名手稿",
                author = "佚名",
                publisher = "",
                description = "",
                clcCode = "",
            ),
        )
        assertEquals(1, result.categoryId)
        assertEquals("文学与小说", result.categoryName)
        assertEquals("A", result.zone)
        assertEquals("#D97706", result.colorHex)
        assertEquals(0.0, result.score, 0.0)
        assertTrue(result.matchedSignals.isEmpty())
        assertTrue(result.isFallback)
        assertFalse(result.isManualOverride)
    }

    @Test
    fun manualAdjustmentOverridesAutomaticResult() {
        val literature = BookClassificationInput(
            title = "长篇小说",
            author = "余华",
            publisher = "作家出版社",
            description = "一部关于时代变迁与人物命运的小说。",
            clcCode = "I247.57",
        )
        assertEquals(1, classifier.classify(literature).categoryId)

        val adjusted = classifier.classify(literature, manualCategoryId = 13)
        assertEquals(13, adjusted.categoryId)
        assertEquals("计算机与互联网", adjusted.categoryName)
        assertEquals("D", adjusted.zone)
        assertEquals("#7C3AED", adjusted.colorHex)
        assertTrue(adjusted.isManualOverride)
        assertFalse(adjusted.isFallback)
        assertEquals(listOf("manual:13"), adjusted.matchedSignals)

        val manual = classifier.manualCategory(21)
        assertNotNull(manual)
        assertEquals("少儿与绘本", manual!!.categoryName)
        assertTrue(manual.isManualOverride)
        assertNull(classifier.manualCategory(0))
        assertNull(classifier.manualCategory(22))

        assertThrows(IllegalArgumentException::class.java) {
            classifier.classify(literature, manualCategoryId = 99)
        }
    }

    @Test
    fun malformedOrIncompleteRulesAreRejected() {
        assertThrows(IllegalArgumentException::class.java) {
            CategoryClassifier.fromJson("{}")
        }
        assertThrows(IllegalArgumentException::class.java) {
            CategoryClassifier.fromJson("{not-json")
        }
        val original = loadRulesJson()
        val wrongColor = original.replaceFirst("\"#D97706\"", "\"#GGGGGG\"")
        assertTrue(wrongColor != original)
        assertThrows(IllegalArgumentException::class.java) {
            CategoryClassifier.fromJson(wrongColor)
        }
        val duplicateId = original.replaceFirst("\"id\": 2,", "\"id\": 1,")
        assertTrue(duplicateId != original)
        assertThrows(IllegalArgumentException::class.java) {
            CategoryClassifier.fromJson(duplicateId)
        }
        val renamed = original.replaceFirst(
            "\"name\": \"少儿与绘本\"",
            "\"name\": \"被移除的分类\"",
        )
        // Renaming alone is valid; out-of-range or missing categories are not.
        assertEquals(21, CategoryClassifier.fromJson(renamed).categories.size)
        val badId = original.replaceFirst("\"id\": 21,", "\"id\": 22,")
        assertTrue(badId != original)
        assertThrows(IllegalArgumentException::class.java) {
            CategoryClassifier.fromJson(badId)
        }
        val missingLast = original.replace(
            Regex("(?s),\\s*\\{\\s*\"id\": 21,.*?\\n  \\]\\n\\}"),
            "\n  ]\n}",
        )
        assertTrue(missingLast != original)
        assertThrows(IllegalArgumentException::class.java) {
            CategoryClassifier.fromJson(missingLast)
        }
    }

    private fun loadRulesJson(): String = loadUtf8("src/main/assets/category_rules.json")

    private fun loadUtf8(relativePath: String): String {
        val normalized = relativePath.replace('/', File.separatorChar)
        val candidates = listOf(
            File(normalized),
            File("app" + File.separator + normalized),
            File(".." + File.separator + normalized),
        )
        val file = candidates.firstOrNull { it.isFile }
            ?: error("Cannot find asset file: $relativePath (cwd=${File("").absolutePath})")
        return file.readText(Charsets.UTF_8).also {
            assertTrue(it.isNotEmpty())
            assertTrue(it.lowercase(Locale.ROOT).contains("文学与小说"))
        }
    }
}

package dev.pts.mobile

/** Stable wire/storage values. A draft keeps its category even when the next choice changes. */
object TaskCategory {
    const val ACTIVE = "active"
    const val INACTIVE = "inactive"
    const val IDEA = "idea"
    val values = listOf(ACTIVE, INACTIVE, IDEA)

    fun requireValid(category: String): String {
        require(category in values) { "Выберите категорию задачи" }
        return category
    }

    fun label(category: String): String = when (category) {
        ACTIVE -> "Активная"
        INACTIVE -> "Неактивная"
        IDEA -> "Идея"
        else -> "Неизвестная категория"
    }
}

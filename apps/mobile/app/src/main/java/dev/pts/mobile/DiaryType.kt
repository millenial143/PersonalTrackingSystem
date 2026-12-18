package dev.pts.mobile

import org.json.JSONArray

data class DiaryType(val id: String, val name: String) {
    companion object {
        fun parse(array: JSONArray): List<DiaryType> {
            require(array.length() <= 1000) { "Слишком много типов дневника" }
            val types = (0 until array.length()).map { index ->
                val item = array.getJSONObject(index)
                val id = item.getString("id")
                val name = item.getString("name")
                require(id.matches(Regex("[a-z][a-z0-9_-]{0,47}")) && name.isNotBlank() && name.length <= 200) { "Некорректный тип дневника" }
                DiaryType(id, name)
            }
            require(types.map { it.id }.distinct().size == types.size) { "Типы дневника повторяются" }
            return types
        }
    }
}

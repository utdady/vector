package app.vector

import org.json.JSONArray
import org.json.JSONObject

data class Snapshot(
    val today: String,
    val todayTasks: List<TaskRow>,
    val inboxTriage: List<TaskRow>,
    val inboxDue: List<TaskRow>,
    val upcoming: List<TaskRow>,
    val goals: List<GoalRow>,
    val habits: List<HabitRow>,
    val effortPct: Int?,
    val weeklyEffort: Double?,
) {
    companion object {
        val empty = Snapshot("", emptyList(), emptyList(), emptyList(), emptyList(), emptyList(), emptyList(), null, null)
    }
}

data class TaskRow(
    val id: Long,
    val title: String,
    val dueDate: String?,
    val dueTime: String?,
    val priority: String,
    val tags: String,
    val done: Boolean,
    val goalId: Long?,
    val goalTitle: String?,
    val overdue: Boolean,
    val notes: String,
    val stepDone: Long,
    val stepTotal: Long,
)

data class GoalRow(
    val id: Long,
    val title: String,
    val category: String,
    val status: String,
    val progress: Double?,
    val openTasks: Int,
)

data class HabitRow(
    val id: Long,
    val name: String,
    val goalTitle: String,
    val targetPerWeek: Long,
    val loggedToday: Boolean,
    val weekCount: Long,
    val streak: Int,
)

class StoreException(message: String) : Exception(message)

fun parseSnapshot(raw: String): Snapshot {
    val obj = JSONObject(raw)
    if (!obj.has("today")) {
        throw StoreException(obj.optString("error", "The Vector core returned nothing."))
    }
    return Snapshot(
        today = obj.getString("today"),
        todayTasks = obj.getJSONArray("today_tasks").tasks(),
        inboxTriage = obj.getJSONArray("inbox_triage").tasks(),
        inboxDue = obj.getJSONArray("inbox_due").tasks(),
        upcoming = obj.getJSONArray("upcoming").tasks(),
        goals = obj.getJSONArray("goals").goals(),
        habits = obj.getJSONArray("habits").habits(),
        effortPct = obj.optIntOrNull("effort_pct"),
        weeklyEffort = obj.optDoubleOrNull("weekly_effort"),
    )
}

private fun JSONArray.tasks(): List<TaskRow> = (0 until length()).map { index ->
    val obj = getJSONObject(index)
    TaskRow(
        id = obj.getLong("id"),
        title = obj.getString("title"),
        dueDate = obj.optStringOrNull("due_date"),
        dueTime = obj.optStringOrNull("due_time"),
        priority = obj.getString("priority"),
        tags = obj.getString("tags"),
        done = obj.getBoolean("done"),
        goalId = obj.optLongOrNull("goal_id"),
        goalTitle = obj.optStringOrNull("goal_title"),
        overdue = obj.getBoolean("overdue"),
        notes = obj.getString("notes"),
        stepDone = obj.getLong("step_done"),
        stepTotal = obj.getLong("step_total"),
    )
}

private fun JSONArray.goals(): List<GoalRow> = (0 until length()).map { index ->
    val obj = getJSONObject(index)
    GoalRow(
        id = obj.getLong("id"),
        title = obj.getString("title"),
        category = obj.getString("category"),
        status = obj.getString("status"),
        progress = obj.optDoubleOrNull("progress"),
        openTasks = obj.getInt("open_tasks"),
    )
}

private fun JSONArray.habits(): List<HabitRow> = (0 until length()).map { index ->
    val obj = getJSONObject(index)
    HabitRow(
        id = obj.getLong("id"),
        name = obj.getString("name"),
        goalTitle = obj.getString("goal_title"),
        targetPerWeek = obj.getLong("target_per_week"),
        loggedToday = obj.getBoolean("logged_today"),
        weekCount = obj.getLong("week_count"),
        streak = obj.getInt("streak"),
    )
}

private fun JSONObject.optStringOrNull(key: String): String? =
    if (!has(key) || isNull(key)) null else getString(key)

private fun JSONObject.optLongOrNull(key: String): Long? =
    if (!has(key) || isNull(key)) null else getLong(key)

private fun JSONObject.optIntOrNull(key: String): Int? =
    if (!has(key) || isNull(key)) null else getInt(key)

private fun JSONObject.optDoubleOrNull(key: String): Double? =
    if (!has(key) || isNull(key)) null else getDouble(key)

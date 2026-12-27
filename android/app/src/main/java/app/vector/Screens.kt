package app.vector

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.CheckCircle
import androidx.compose.material.icons.outlined.Circle
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilterChip
import androidx.compose.material3.FilterChipDefaults
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import org.json.JSONObject
import java.time.LocalDate

@Composable
fun TaskListScreen(
    model: VectorViewModel,
    title: String,
    subtitle: String,
    sections: List<Pair<String, List<TaskRow>>>,
    defaultDueToday: Boolean,
    empty: String,
) {
    var selected by remember { mutableStateOf<TaskRow?>(null) }
    val blank = sections.all { it.second.isEmpty() }

    Column(Modifier.fillMaxSize().background(Canvas).imePadding()) {
        ScreenHeader(title, subtitle)
        LazyColumn(Modifier.weight(1f).fillMaxWidth()) {
            if (blank) {
                item {
                    Text(empty, color = Muted, fontFamily = Inter, modifier = Modifier.padding(20.dp))
                }
            }
            sections.forEach { (label, tasks) ->
                if (tasks.isNotEmpty()) {
                    item {
                        Text(
                            label,
                            color = Muted,
                            fontFamily = Inter,
                            fontWeight = FontWeight.Medium,
                            fontSize = 13.sp,
                            modifier = Modifier.padding(start = 20.dp, top = 16.dp, bottom = 6.dp),
                        )
                    }
                    items(tasks, key = { it.id }) { task ->
                        TaskRowView(task, onToggle = {
                            model.run(JSONObject().put("op", "set_done").put("id", task.id).put("done", !task.done))
                        }, onOpen = { selected = task })
                    }
                }
            }
            item { Spacer(Modifier.height(12.dp)) }
        }
        QuickAddBar(model, defaultDueToday)
    }

    selected?.let { task ->
        TaskDetail(model, task, onDismiss = { selected = null })
    }
}

@Composable
private fun ScreenHeader(title: String, subtitle: String) {
    Column(
        Modifier
            .fillMaxWidth()
            .statusBarsPadding()
            .padding(start = 20.dp, end = 20.dp, top = 12.dp, bottom = 8.dp),
    ) {
        Text(title, color = TextPrimary, fontFamily = SpaceGrotesk, fontWeight = FontWeight.Medium, fontSize = 32.sp)
        if (subtitle.isNotEmpty()) {
            Text(subtitle, color = Muted, fontFamily = Inter, fontSize = 14.sp, modifier = Modifier.padding(top = 4.dp))
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun TaskRowView(task: TaskRow, onToggle: () -> Unit, onOpen: () -> Unit) {
    Row(
        Modifier
            .fillMaxWidth()
            .clickable(onClick = onOpen)
            .padding(horizontal = 12.dp, vertical = 8.dp),
        verticalAlignment = Alignment.Top,
    ) {
        IconButton(onClick = onToggle) {
            Icon(
                imageVector = if (task.done) Icons.Filled.CheckCircle else Icons.Outlined.Circle,
                contentDescription = if (task.done) "Mark open" else "Mark done",
                tint = if (task.done) Accent else Muted,
            )
        }
        Column(Modifier.weight(1f).padding(top = 10.dp, end = 8.dp)) {
            Text(
                task.title,
                color = if (task.done) Muted else TextPrimary,
                fontFamily = Inter,
                fontSize = 16.sp,
                textDecoration = if (task.done) TextDecoration.LineThrough else TextDecoration.None,
            )
            FlowRow(
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalArrangement = Arrangement.spacedBy(2.dp),
                modifier = Modifier.padding(top = 4.dp),
            ) {
                if (task.overdue) {
                    Meta("Overdue", Danger)
                } else if (task.dueDate != null) {
                    Meta(task.dueDate, Teal)
                }
                task.dueTime?.let { Meta(it, TextSecondary) }
                task.goalTitle?.let { Meta(it, Accent) }
                if (task.priority == "high") Meta("High", Amber)
                if (task.stepTotal > 0) Meta("${task.stepDone}/${task.stepTotal}", Muted)
            }
        }
    }
    HorizontalDivider(color = Hairline, modifier = Modifier.padding(start = 56.dp))
}

@Composable
private fun Meta(text: String, color: androidx.compose.ui.graphics.Color) {
    Text(text, color = color, fontFamily = Inter, fontSize = 12.sp)
}

@Composable
private fun QuickAddBar(model: VectorViewModel, defaultDueToday: Boolean) {
    Column(Modifier.fillMaxWidth()) {
        HorizontalDivider(color = Hairline)
        Row(
            Modifier
                .fillMaxWidth()
                .background(Elevated)
                .padding(horizontal = 12.dp, vertical = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            OutlinedTextField(
                value = model.draft,
                onValueChange = { model.draft = it },
                modifier = Modifier.weight(1f),
                placeholder = {
                    Text(if (defaultDueToday) "Add to today" else "Add to inbox", color = Muted, fontFamily = Inter)
                },
                singleLine = true,
                keyboardOptions = KeyboardOptions(imeAction = ImeAction.Done),
                keyboardActions = KeyboardActions(onDone = { model.add(defaultDueToday) }),
                colors = fieldColors(),
            )
            Spacer(Modifier.width(8.dp))
            Button(
                onClick = { model.add(defaultDueToday) },
                enabled = model.draft.isNotBlank(),
                colors = ButtonDefaults.buttonColors(containerColor = Accent, contentColor = OnAccent, disabledContainerColor = Hairline),
            ) {
                Text("Add", fontFamily = Inter, fontWeight = FontWeight.Medium)
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class, ExperimentalLayoutApi::class)
@Composable
private fun TaskDetail(model: VectorViewModel, task: TaskRow, onDismiss: () -> Unit) {
    var title by remember(task.id) { mutableStateOf(task.title) }
    var notes by remember(task.id) { mutableStateOf(task.notes) }
    var priority by remember(task.id) { mutableStateOf(task.priority.ifBlank { "medium" }) }
    var due by remember(task.id) { mutableStateOf(task.dueDate.orEmpty()) }
    var confirmDelete by remember(task.id) { mutableStateOf(false) }
    val tomorrow = remember(model.snapshot.today) {
        runCatching { LocalDate.parse(model.snapshot.today).plusDays(1).toString() }.getOrNull()
    }

    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
        containerColor = Elevated,
    ) {
        Column(
            Modifier
                .fillMaxWidth()
                .verticalScroll(rememberScrollState())
                .imePadding()
                .padding(horizontal = 20.dp, vertical = 8.dp)
                .padding(bottom = 28.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Text("Edit task", color = TextPrimary, fontFamily = SpaceGrotesk, fontWeight = FontWeight.Medium, fontSize = 22.sp)
            OutlinedTextField(
                value = title,
                onValueChange = { title = it },
                label = { Text("Title", fontFamily = Inter) },
                singleLine = true,
                colors = fieldColors(),
                modifier = Modifier.fillMaxWidth(),
            )
            OutlinedTextField(
                value = notes,
                onValueChange = { notes = it },
                label = { Text("Notes", fontFamily = Inter) },
                minLines = 3,
                maxLines = 6,
                colors = fieldColors(),
                modifier = Modifier.fillMaxWidth(),
            )
            Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                Text("Priority", color = Muted, fontFamily = Inter, fontSize = 12.sp)
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    listOf("low" to "Low", "medium" to "Medium", "high" to "High").forEach { (key, label) ->
                        FilterChip(
                            selected = priority == key,
                            onClick = { priority = key },
                            label = { Text(label, fontFamily = Inter) },
                            colors = FilterChipDefaults.filterChipColors(
                                selectedContainerColor = Accent,
                                selectedLabelColor = OnAccent,
                                containerColor = Canvas,
                                labelColor = TextSecondary,
                            ),
                        )
                    }
                }
            }
            Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                Text("Due date (YYYY-MM-DD)", color = Muted, fontFamily = Inter, fontSize = 12.sp)
                OutlinedTextField(
                    value = due,
                    onValueChange = { due = it },
                    placeholder = { Text("No date", color = Muted, fontFamily = Inter) },
                    singleLine = true,
                    colors = fieldColors(),
                    modifier = Modifier.fillMaxWidth(),
                )
                FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    TextButton(onClick = { due = model.snapshot.today }) {
                        Text("Today", color = Accent, fontFamily = Inter)
                    }
                    tomorrow?.let { tmr ->
                        TextButton(onClick = { due = tmr }) {
                            Text("Tomorrow", color = TextPrimary, fontFamily = Inter)
                        }
                    }
                    if (due.isNotBlank()) {
                        TextButton(onClick = { due = "" }) {
                            Text("Clear", color = TextSecondary, fontFamily = Inter)
                        }
                    }
                }
            }
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Button(
                    onClick = {
                        val trimmedDue = due.trim()
                        val cmd = JSONObject()
                            .put("op", "update_task")
                            .put("id", task.id)
                            .put("title", title.trim())
                            .put("notes", notes)
                            .put("priority", priority)
                            .put("due", if (trimmedDue.isEmpty()) JSONObject.NULL else trimmedDue)
                        model.run(cmd)
                        onDismiss()
                    },
                    enabled = title.isNotBlank(),
                    colors = ButtonDefaults.buttonColors(containerColor = Accent, contentColor = OnAccent, disabledContainerColor = Hairline),
                ) {
                    Text("Save", fontFamily = Inter, fontWeight = FontWeight.Medium)
                }
                TextButton(onClick = {
                    model.run(JSONObject().put("op", "set_done").put("id", task.id).put("done", !task.done))
                    onDismiss()
                }) {
                    Text(if (task.done) "Reopen" else "Mark done", color = TextPrimary, fontFamily = Inter)
                }
                Spacer(Modifier.weight(1f))
                TextButton(onClick = {
                    if (confirmDelete) {
                        model.run(JSONObject().put("op", "delete_task").put("id", task.id))
                        onDismiss()
                    } else {
                        confirmDelete = true
                    }
                }) {
                    Text(if (confirmDelete) "Confirm delete" else "Delete", color = Danger, fontFamily = Inter)
                }
            }
        }
    }
}

@Composable
fun DashboardScreen(model: VectorViewModel) {
    val openToday = model.snapshot.todayTasks.count { !it.done }
    val effort = model.snapshot.weeklyEffort?.let { "${it.toInt()}%" } ?: "No logs yet"
    LazyColumn(Modifier.fillMaxSize().background(Canvas)) {
        item { ScreenHeader("Dashboard", "Effort, habits, and goals") }
        item { SectionLabel("Effort") }
        item { InfoRow("This week", effort) }
        item { InfoRow("Open today", openToday.toString()) }
        item { SectionLabel("Habits") }
        if (model.snapshot.habits.isEmpty()) {
            item {
                Text(
                    "No habits yet. They show up after a goal has habit check-ins.",
                    color = Muted,
                    fontFamily = Inter,
                    modifier = Modifier.padding(horizontal = 20.dp, vertical = 8.dp),
                )
            }
        }
        items(model.snapshot.habits, key = { it.id }) { habit ->
            Row(
                Modifier
                    .fillMaxWidth()
                    .clickable { model.run(JSONObject().put("op", "toggle_habit").put("id", habit.id)) }
                    .padding(horizontal = 12.dp, vertical = 8.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Icon(
                    imageVector = if (habit.loggedToday) Icons.Filled.CheckCircle else Icons.Outlined.Circle,
                    contentDescription = if (habit.loggedToday) "Logged today" else "Log habit",
                    tint = if (habit.loggedToday) Accent else Muted,
                    modifier = Modifier.padding(12.dp),
                )
                Column {
                    Text(habit.name, color = TextPrimary, fontFamily = Inter, fontSize = 16.sp)
                    Text(
                        "${habit.goalTitle}, ${habit.weekCount}/${habit.targetPerWeek} this week",
                        color = Muted,
                        fontFamily = Inter,
                        fontSize = 12.sp,
                    )
                }
            }
        }
        item { SectionLabel("Goals") }
        items(model.snapshot.goals.filter { it.status == "active" }, key = { it.id }) { goal ->
            Row(
                Modifier.fillMaxWidth().padding(horizontal = 20.dp, vertical = 10.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Column(Modifier.weight(1f)) {
                    Text(goal.title, color = TextPrimary, fontFamily = Inter, fontSize = 16.sp)
                    Text(goal.category, color = Muted, fontFamily = Inter, fontSize = 12.sp)
                }
                Text("${goal.openTasks} open", color = TextSecondary, fontFamily = Inter, fontSize = 13.sp)
            }
        }
        item { Spacer(Modifier.height(24.dp)) }
    }
}

@Composable
fun GoalsScreen(model: VectorViewModel) {
    var title by remember { mutableStateOf("") }
    var area by remember { mutableStateOf("") }
    LazyColumn(Modifier.fillMaxSize().background(Canvas).imePadding()) {
        item { ScreenHeader("Goals", "Add a goal, then link tasks from quick add.") }
        item {
            Column(Modifier.padding(horizontal = 20.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                OutlinedTextField(title, { title = it }, label = { Text("Title") }, singleLine = true, colors = fieldColors(), modifier = Modifier.fillMaxWidth())
                OutlinedTextField(area, { area = it }, label = { Text("Area") }, singleLine = true, colors = fieldColors(), modifier = Modifier.fillMaxWidth())
                Button(
                    onClick = {
                        model.run(JSONObject().put("op", "add_goal").put("title", title.trim()).put("area", area.trim()))
                        title = ""
                        area = ""
                    },
                    enabled = title.isNotBlank() && area.isNotBlank(),
                    colors = ButtonDefaults.buttonColors(containerColor = Accent, contentColor = OnAccent, disabledContainerColor = Hairline),
                ) { Text("Add goal", fontFamily = Inter) }
            }
        }
        item { SectionLabel("Goals") }
        if (model.snapshot.goals.isEmpty()) {
            item { Text("No goals yet.", color = Muted, fontFamily = Inter, modifier = Modifier.padding(20.dp)) }
        }
        items(model.snapshot.goals, key = { it.id }) { goal ->
            Column(Modifier.fillMaxWidth().padding(horizontal = 20.dp, vertical = 10.dp)) {
                Text(goal.title, color = TextPrimary, fontFamily = Inter, fontSize = 16.sp)
                Text("${goal.category}, ${goal.openTasks} open, ${goal.status}", color = Muted, fontFamily = Inter, fontSize = 12.sp)
                goal.progress?.let { progress ->
                    LinearProgressIndicator(
                        progress = { progress.toFloat().coerceIn(0f, 1f) },
                        modifier = Modifier.fillMaxWidth().padding(top = 8.dp),
                        color = Accent,
                        trackColor = Hairline,
                    )
                }
            }
        }
        item { Spacer(Modifier.height(24.dp)) }
    }
}

@Composable
fun MoreScreen() {
    Column(Modifier.fillMaxSize().background(Canvas)) {
        ScreenHeader("More", "This device keeps its own Vector database.")
        Text(
            "Nothing syncs. Tasks, goals, and habits stay on this device.",
            color = TextSecondary,
            fontFamily = Inter,
            modifier = Modifier.padding(horizontal = 20.dp, vertical = 8.dp),
        )
        SectionLabel("Quick add")
        Text(
            "Same tokens as the desktop app: !high, #tag, @today, @friday, @5pm.",
            color = TextSecondary,
            fontFamily = Inter,
            modifier = Modifier.padding(horizontal = 20.dp, vertical = 8.dp),
        )
    }
}

@Composable
private fun SectionLabel(text: String) {
    Text(
        text,
        color = Muted,
        fontFamily = Inter,
        fontWeight = FontWeight.Medium,
        fontSize = 13.sp,
        modifier = Modifier.padding(start = 20.dp, top = 18.dp, bottom = 4.dp),
    )
}

@Composable
private fun InfoRow(label: String, value: String) {
    Row(Modifier.fillMaxWidth().padding(horizontal = 20.dp, vertical = 10.dp)) {
        Text(label, color = TextPrimary, fontFamily = Inter, modifier = Modifier.weight(1f))
        Text(value, color = TextSecondary, fontFamily = Inter)
    }
}

@Composable
private fun fieldColors() = OutlinedTextFieldDefaults.colors(
    focusedTextColor = TextPrimary,
    unfocusedTextColor = TextPrimary,
    focusedBorderColor = Accent,
    unfocusedBorderColor = Hairline,
    cursorColor = Accent,
    focusedLabelColor = Accent,
    unfocusedLabelColor = Muted,
    focusedContainerColor = Elevated,
    unfocusedContainerColor = Elevated,
)

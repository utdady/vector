package app.vector

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Flag
import androidx.compose.material.icons.outlined.GridView
import androidx.compose.material.icons.outlined.Inbox
import androidx.compose.material.icons.outlined.MoreHoriz
import androidx.compose.material.icons.outlined.WbSunny
import androidx.compose.material3.Icon
import androidx.compose.material3.NavigationBar
import androidx.compose.material3.NavigationBarItem
import androidx.compose.material3.NavigationBarItemDefaults
import androidx.compose.material3.NavigationRail
import androidx.compose.material3.NavigationRailItem
import androidx.compose.material3.NavigationRailItemDefaults
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

private enum class Screen(val title: String, val icon: ImageVector) {
    Today("Today", Icons.Outlined.WbSunny),
    Inbox("Inbox", Icons.Outlined.Inbox),
    Dashboard("Dashboard", Icons.Outlined.GridView),
    Goals("Goals", Icons.Outlined.Flag),
    More("More", Icons.Outlined.MoreHoriz),
}

@Composable
fun VectorRoot(model: VectorViewModel) {
    var screen by rememberSaveable { mutableStateOf(Screen.Today) }

    BoxWithConstraints(Modifier.fillMaxSize().background(Canvas)) {
        val wide = maxWidth >= 600.dp
        Scaffold(
            containerColor = Canvas,
            bottomBar = {
                if (!wide) {
                    NavigationBar(containerColor = Elevated) {
                        Screen.entries.forEach { item ->
                            NavigationBarItem(
                                selected = screen == item,
                                onClick = { screen = item },
                                icon = { Icon(item.icon, contentDescription = item.title) },
                                label = { Text(item.title, fontFamily = Inter, fontSize = 11.sp) },
                                colors = NavigationBarItemDefaults.colors(
                                    selectedIconColor = OnAccent,
                                    selectedTextColor = Accent,
                                    indicatorColor = Accent,
                                    unselectedIconColor = Muted,
                                    unselectedTextColor = Muted,
                                ),
                            )
                        }
                    }
                }
            },
        ) { padding ->
            Row(Modifier.fillMaxSize().padding(padding)) {
                if (wide) {
                    NavigationRail(containerColor = Elevated, modifier = Modifier.statusBarsPadding()) {
                        Text(
                            "Vector",
                            color = TextPrimary,
                            fontFamily = SpaceGrotesk,
                            fontWeight = FontWeight.Medium,
                            fontSize = 18.sp,
                            modifier = Modifier.padding(vertical = 16.dp),
                        )
                        Screen.entries.forEach { item ->
                            NavigationRailItem(
                                selected = screen == item,
                                onClick = { screen = item },
                                icon = { Icon(item.icon, contentDescription = item.title) },
                                label = { Text(item.title, fontFamily = Inter) },
                                colors = NavigationRailItemDefaults.colors(
                                    selectedIconColor = OnAccent,
                                    selectedTextColor = Accent,
                                    indicatorColor = Accent,
                                    unselectedIconColor = Muted,
                                    unselectedTextColor = Muted,
                                ),
                            )
                        }
                    }
                }
                Column(Modifier.weight(1f).fillMaxSize()) {
                    model.error?.let { message ->
                        Text(
                            message,
                            color = Danger,
                            fontFamily = Inter,
                            fontSize = 13.sp,
                            modifier = Modifier
                                .fillMaxWidth()
                                .background(Elevated)
                                .statusBarsPadding()
                                .padding(horizontal = 16.dp, vertical = 10.dp),
                        )
                    }
                    Box(Modifier.weight(1f).fillMaxWidth()) {
                        when (screen) {
                            Screen.Today -> TaskListScreen(
                                model = model,
                                title = "Today",
                                subtitle = model.snapshot.today.ifEmpty { "Today" },
                                sections = listOf(
                                    "Today" to model.snapshot.todayTasks,
                                    "Upcoming" to model.snapshot.upcoming,
                                ),
                                defaultDueToday = true,
                                empty = "Nothing due today. Add a task, or pull one in from Inbox.",
                            )
                            Screen.Inbox -> TaskListScreen(
                                model = model,
                                title = "Inbox",
                                subtitle = "Triage undated tasks, then clear what is due.",
                                sections = listOf(
                                    "To triage" to model.snapshot.inboxTriage,
                                    "Due today" to model.snapshot.inboxDue,
                                ),
                                defaultDueToday = false,
                                empty = "Inbox is clear.",
                            )
                            Screen.Dashboard -> DashboardScreen(model)
                            Screen.Goals -> GoalsScreen(model)
                            Screen.More -> MoreScreen()
                        }
                    }
                }
            }
        }
    }
}

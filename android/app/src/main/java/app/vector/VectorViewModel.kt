package app.vector

import android.app.Application
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONObject
import java.io.File

class VectorViewModel(application: Application) : AndroidViewModel(application) {
    var snapshot by mutableStateOf(Snapshot.empty)
        private set
    var error by mutableStateOf<String?>(null)
        private set
    var draft by mutableStateOf("")

    private val store: CoreStore? = try {
        val db = File(application.filesDir, "Vector/vector.db")
        CoreStore(db.absolutePath)
    } catch (failure: Exception) {
        error = failure.message ?: "Could not open the Vector database."
        null
    }

    init {
        reload()
    }

    fun reload() {
        val store = store ?: return
        viewModelScope.launch {
            runCatching { withContext(Dispatchers.IO) { store.snapshot() } }
                .onSuccess {
                    snapshot = it
                    error = null
                }
                .onFailure { error = it.message ?: "Could not read the Vector database." }
        }
    }

    fun run(command: JSONObject) {
        val store = store ?: return
        viewModelScope.launch {
            runCatching { withContext(Dispatchers.IO) { store.command(command) } }
                .onSuccess {
                    snapshot = it
                    error = null
                }
                .onFailure { error = it.message ?: "Could not save that change." }
        }
    }

    fun add(defaultDueToday: Boolean) {
        val text = draft.trim()
        if (text.isEmpty()) return
        val store = store ?: return
        viewModelScope.launch {
            val command = JSONObject()
                .put("op", "add")
                .put("text", text)
                .put("default_due_today", defaultDueToday)
            runCatching { withContext(Dispatchers.IO) { store.command(command) } }
                .onSuccess {
                    snapshot = it
                    error = null
                    draft = ""
                }
                .onFailure { error = it.message ?: "Could not add that task." }
        }
    }

    override fun onCleared() {
        store?.close()
        super.onCleared()
    }
}

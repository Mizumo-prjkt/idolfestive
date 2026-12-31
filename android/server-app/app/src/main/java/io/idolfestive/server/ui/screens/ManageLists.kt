package io.idolfestive.server.ui.screens

import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import io.idolfestive.server.ui.components.ExpressiveActionWrap
import io.idolfestive.server.ui.components.ExpressiveFilterChip
import org.json.JSONObject

private data class Gift(val name: String, val type: Int, val id: Int, val amount: Int)

private val gifts = listOf(
    Gift("Star Gems", 1, 0, 5000),
    Gift("Gold", 10, 0, 10000000),
    Gift("Card EXP", 4, 0, 100000),
    Gift("Show Candy", 17, 1301, 20),
    Gift("Skip Tickets", 28, 16001, 50),
    Gift("School Idol Wishes", 13, 1805, 50),
    Gift("UR Scouting Tickets", 9, 9015, 10),
    Gift("Custom", 1, 0, 1),
)

@Composable
internal fun PresentEditor(userId: Long, busy: Boolean, send: (JSONObject) -> Unit) {
    var gift by remember(userId) { mutableStateOf(gifts.first()) }
    var amount by remember(gift) { mutableStateOf(gift.amount.toString()) }
    var type by remember(gift) { mutableStateOf(gift.type.toString()) }
    var id by remember(gift) { mutableStateOf(gift.id.toString()) }
    var title by remember(gift) { mutableStateOf("") }
    Text("Send a present", style = MaterialTheme.typography.titleMedium)
    ManagePicker(gifts.map { it.name }, gift.name) { name -> gift = gifts.first { it.name == name } }
    if (gift == gifts.last()) {
        OutlinedTextField(type, { type = it.filter(Char::isDigit) }, label = { Text("Content type") })
        OutlinedTextField(id, { id = it.filter(Char::isDigit) }, label = { Text("Content ID") })
    }
    OutlinedTextField(amount, { amount = it.filter(Char::isDigit) }, label = { Text("Amount") })
    OutlinedTextField(title, { title = it }, label = { Text("Gift message (optional)") })
    OutlinedButton(
        enabled = !busy && amount.toIntOrNull() in 1..Int.MAX_VALUE && type.toIntOrNull() in 1..Int.MAX_VALUE &&
            id.toIntOrNull() in 0..Int.MAX_VALUE,
        onClick = {
            send(JSONObject().apply {
                put("method", "add_present")
                put("user_id", userId)
                put("content_type", type.toInt())
                put("content_id", id.toInt())
                put("amount", amount.toInt())
                put("title", title.trim())
            })
        },
    ) { Text("Send to #$userId") }
}

@Composable
internal fun ManagePicker(options: List<String>, selected: String, select: (String) -> Unit) {
    ExpressiveActionWrap {
        options.forEach { option ->
            ExpressiveFilterChip(label = option, selected = selected == option, onClick = { select(option) })
        }
    }
}

@Composable
internal fun ManageRows(
    rows: List<JSONObject>,
    searchLabel: String? = null,
    pageSize: Int = 10,
    row: @Composable (Int, JSONObject) -> Unit,
) {
    var query by remember { mutableStateOf("") }
    var page by remember(query) { mutableIntStateOf(0) }
    if (searchLabel != null && rows.isNotEmpty()) {
        OutlinedTextField(
            value = query,
            onValueChange = { query = it },
            label = { Text(searchLabel) },
            singleLine = true,
            modifier = Modifier.fillMaxWidth(),
        )
    }
    val results = remember(rows, query) {
        val search = query.trim()
        if (search.isEmpty()) rows else rows.filter { item ->
            item.keys().asSequence().any { item.optString(it).contains(search, ignoreCase = true) }
        }
    }
    val last = (results.size - 1).coerceAtLeast(0) / pageSize
    val current = page.coerceIn(0, last)
    val first = current * pageSize
    val end = minOf(first + pageSize, results.size)
    if (results.isEmpty()) {
        Text(if (rows.isEmpty()) "No entries." else "No matches.", style = MaterialTheme.typography.bodyMedium)
        return
    }
    if (last > 0) {
        ExpressiveActionWrap {
            OutlinedButton(onClick = { page = current - 1 }, enabled = current > 0) { Text("Previous") }
            OutlinedButton(onClick = { page = current + 1 }, enabled = current < last) { Text("Next") }
        }
        Text("${first + 1} to $end of ${results.size}", style = MaterialTheme.typography.labelLarge)
    }
    for (index in first until end) row(index, results[index])
}

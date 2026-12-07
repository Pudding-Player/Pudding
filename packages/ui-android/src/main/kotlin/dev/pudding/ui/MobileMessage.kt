package dev.pudding.ui

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInVertically
import androidx.compose.animation.slideOutVertically
import androidx.compose.foundation.layout.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.delay

internal data class MobileNotice(
    val owner: Any,
    val text: String,
    val error: Boolean,
    val actionLabel: String?,
    val action: () -> Unit,
)

class PuddingMessages internal constructor() {
    internal var current by mutableStateOf<MobileNotice?>(null)
        private set

    fun show(text: String, actionLabel: String? = null, action: () -> Unit = {}) {
        show(Any(), text, false, actionLabel, action)
    }

    internal fun show(owner: Any, text: String, error: Boolean, actionLabel: String?, action: () -> Unit) {
        if (text.isNotBlank()) current = MobileNotice(owner, text, error, actionLabel, action)
    }

    internal fun dismiss(owner: Any) {
        if (current?.owner == owner) current = null
    }
}

private val LocalMessages = staticCompositionLocalOf { PuddingMessages() }

@Composable
fun puddingMessages(): PuddingMessages = LocalMessages.current

/** 受控字段的报错独立宣布，不参加表单测量。 */
@Composable
internal fun PuddingErrorMessage(text: String?, retry: (() -> Unit)? = null) {
    val messages = puddingMessages()
    val owner = remember { Any() }
    val latestRetry by rememberUpdatedState(retry)
    DisposableEffect(messages, text) {
        if (!text.isNullOrBlank()) {
            messages.show(owner, text, true, if (retry != null) "重试" else null) { latestRetry?.invoke() }
        }
        onDispose { messages.dismiss(owner) }
    }
}

@Composable
internal fun PuddingMessageScope(content: @Composable () -> Unit) {
    val messages = remember { PuddingMessages() }
    val current = messages.current
    var retained by remember { mutableStateOf<MobileNotice?>(null) }
    val duration = PuddingTheme.design.motionMillis
    LaunchedEffect(current) {
        if (current != null) {
            retained = current
            delay(if (current.error) 7000 else 4000)
            messages.dismiss(current.owner)
        }
    }
    CompositionLocalProvider(LocalMessages provides messages) {
        Box {
            content()
            Box(Modifier.matchParentSize().safeDrawingPadding()) {
                AnimatedVisibility(
                    visible = current != null,
                    modifier = Modifier.align(Alignment.TopCenter).padding(16.dp),
                    enter = fadeIn(tween(duration)) + slideInVertically(tween(duration)) { -it / 4 },
                    exit = fadeOut(tween(duration)) + slideOutVertically(tween(duration)) { -it / 4 },
                ) {
                    (current ?: retained)?.let { notice ->
                        PuddingSnackbar(
                            notice.text,
                            modifier = Modifier.widthIn(max = 520.dp),
                            actionLabel = notice.actionLabel,
                            onAction = { messages.dismiss(notice.owner); notice.action() },
                            onDismiss = { messages.dismiss(notice.owner) },
                            error = notice.error,
                        )
                    }
                }
            }
        }
    }
}

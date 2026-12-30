package com.aethryonlabs.tervia

import android.accessibilityservice.AccessibilityService
import android.accessibilityservice.GestureDescription
import android.graphics.Path
import android.os.Bundle
import android.view.accessibility.AccessibilityEvent
import android.view.accessibility.AccessibilityNodeInfo

/** Turns viewer mouse and key messages into taps, swipes and typing. */
class Touch : AccessibilityService() {
    companion object { var instance: Touch? = null }
    private var x = 0f
    private var y = 0f
    private var path: Path? = null
    private var since = 0L

    override fun onServiceConnected() { instance = this }
    override fun onDestroy() { instance = null; super.onDestroy() }
    override fun onAccessibilityEvent(event: AccessibilityEvent?) {}
    override fun onInterrupt() {}

    fun handle(message: String, width: Int, height: Int) {
        val p = message.split(" ")
        when (p[0]) {
            "m" -> {
                x = (p.getOrNull(1)?.toFloatOrNull() ?: return).coerceIn(0f, 1f) * (width - 1)
                y = (p.getOrNull(2)?.toFloatOrNull() ?: return).coerceIn(0f, 1f) * (height - 1)
                path?.lineTo(x, y)
            }
            "d" -> if (p.getOrNull(1) == "0") { path = Path().apply { moveTo(x, y) }; since = System.currentTimeMillis() }
                   else gesture(Path().apply { moveTo(x, y) }, 700)
            "u" -> if (p.getOrNull(1) == "0") path?.let { gesture(it, (System.currentTimeMillis() - since).coerceIn(50, 5000)); path = null }
            "w" -> {
                val down = (p.getOrNull(1)?.toIntOrNull() ?: return) > 0
                gesture(Path().apply { moveTo(x, y); lineTo(x, (y + if (down) -height / 4f else height / 4f).coerceIn(0f, height - 1f)) }, 150)
            }
            "kd" -> key(message.substring(3))
        }
    }

    private fun gesture(p: Path, millis: Long) {
        dispatchGesture(GestureDescription.Builder().addStroke(GestureDescription.StrokeDescription(p, 0, millis)).build(), null, null)
    }

    private fun key(k: String) {
        if (k == "Escape") { performGlobalAction(GLOBAL_ACTION_BACK); return }
        if (k == "Meta") { performGlobalAction(GLOBAL_ACTION_HOME); return }
        val node = rootInActiveWindow?.findFocus(AccessibilityNodeInfo.FOCUS_INPUT) ?: return
        val old = if (node.isShowingHintText) "" else node.text?.toString() ?: ""
        val new = when {
            k == "Backspace" -> old.dropLast(1)
            k == "Space" -> "$old "
            k == "Enter" -> "$old\n"
            k.length == 1 -> old + k
            else -> return
        }
        node.performAction(AccessibilityNodeInfo.ACTION_SET_TEXT, Bundle().apply { putCharSequence(AccessibilityNodeInfo.ACTION_ARGUMENT_SET_TEXT_CHARSEQUENCE, new) })
    }
}

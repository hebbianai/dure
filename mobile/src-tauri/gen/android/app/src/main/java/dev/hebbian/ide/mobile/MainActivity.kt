package dev.hebbian.ide.mobile

import android.graphics.Color
import android.os.Bundle
import android.view.View
import android.view.WindowManager
import androidx.activity.SystemBarStyle
import androidx.activity.enableEdgeToEdge
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import androidx.webkit.WebViewCompat

class MainActivity : TauriActivity() {
  private var secret: SecretSheet? = null

  // Called only by the native hub client, on this activity's UI thread.
  fun showSecret(id: Long, description: String) {
    if (isFinishing || isDestroyed || !hasWindowFocus() || secret != null) {
      secretFinished(id, null, 0, null)
      return
    }
    val sheet = SecretSheet(this, description) { label, until, bytes ->
      secret = null
      secretFinished(id, label, until, bytes)
    }
    secret = sheet
    sheet.open()
  }

  private external fun secretFinished(id: Long, label: String?, until: Long, bytes: ByteArray?)
  private external fun secretBackground()

  override fun onPause() {
    secret?.cancel()
    secretBackground()
    super.onPause()
  }

  override fun onCreate(savedInstanceState: Bundle?) {
    // Dure is always dark, so the system bars keep light icons. The default
    // style follows the phone's theme, and a light phone draws dark icons.
    val dark = SystemBarStyle.dark(Color.TRANSPARENT)
    enableEdgeToEdge(statusBarStyle = dark, navigationBarStyle = dark)
    super.onCreate(savedInstanceState)
    if (webViewMajor() < WEBVIEW_MAKES_ROOM) makeRoomForBarsAndKeyboard()
  }

  // An older WebView draws the page under the status bar and the keyboard, and
  // the page can't tell. So the window keeps both off it.
  private fun makeRoomForBarsAndKeyboard() {
    // Before Android 11 the keyboard is an inset only with this mode.
    @Suppress("DEPRECATION")
    window.setSoftInputMode(WindowManager.LayoutParams.SOFT_INPUT_ADJUST_RESIZE)
    val content = findViewById<View>(android.R.id.content)
    content.setBackgroundColor(PAGE_COLOR)
    ViewCompat.setOnApplyWindowInsetsListener(content) { view, insets ->
      val room = insets.getInsets(
        WindowInsetsCompat.Type.systemBars() or
          WindowInsetsCompat.Type.displayCutout() or
          WindowInsetsCompat.Type.ime()
      )
      view.setPadding(room.left, room.top, room.right, room.bottom)
      WindowInsetsCompat.CONSUMED
    }
  }

  private fun webViewMajor(): Int =
    WebViewCompat.getCurrentWebViewPackage(this)
      ?.versionName?.substringBefore('.')?.toIntOrNull() ?: WEBVIEW_MAKES_ROOM

  private companion object {
    // From 139 the WebView shrinks the visual viewport by the keyboard, and
    // from 136 it tells the page the bars as safe-area insets.
    const val WEBVIEW_MAKES_ROOM = 139
    const val PAGE_COLOR = 0xFF242424.toInt()
  }
}

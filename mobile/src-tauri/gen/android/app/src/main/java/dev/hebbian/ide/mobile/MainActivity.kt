package dev.hebbian.ide.mobile

import android.graphics.Color
import android.os.Bundle
import androidx.activity.SystemBarStyle
import androidx.activity.enableEdgeToEdge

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
  }
}

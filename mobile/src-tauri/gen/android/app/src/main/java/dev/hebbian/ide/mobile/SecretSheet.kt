package dev.hebbian.ide.mobile

import android.app.Activity
import android.app.DatePickerDialog
import android.app.Dialog
import android.app.TimePickerDialog
import android.graphics.Color
import android.graphics.Typeface
import android.graphics.drawable.ColorDrawable
import android.graphics.text.LineBreakConfig
import android.os.Build
import android.text.Editable
import android.text.InputType
import android.text.TextWatcher
import android.text.format.DateFormat
import android.view.Gravity
import android.view.View
import android.view.ViewGroup.LayoutParams
import android.view.Window
import android.view.WindowManager.LayoutParams.FLAG_SECURE
import android.view.inputmethod.EditorInfo
import android.widget.Button
import android.widget.EditText
import android.widget.LinearLayout
import android.widget.RadioButton
import android.widget.RadioGroup
import android.widget.ScrollView
import android.widget.TextView
import org.json.JSONObject
import java.nio.ByteBuffer
import java.nio.CharBuffer
import java.util.Calendar

/** A foreground-only secure window. Nothing typed here goes back to the page. */
class SecretSheet(
  private val activity: Activity,
  description: String,
  private val finish: (String?, Long, ByteArray?) -> Unit,
) {
  private val data = JSONObject(description)
  private val words = data.getJSONObject("words")
  private val preview = data.getJSONObject("preview")
  private val card = preview.optJSONObject("card")
  private val dialog = Dialog(activity, android.R.style.Theme_Material_Dialog_NoActionBar)
  private val stack = LinearLayout(dialog.context).apply { orientation = LinearLayout.VERTICAL }
  private var picker: Dialog? = null
  private var label: EditText? = null
  private var value: EditText? = null
  private var deadline: Calendar? = null
  private var done = false
  private val opened = android.os.SystemClock.elapsedRealtime()
  private fun remaining(at: Calendar) = at.timeInMillis - preview.getLong("nowMs") -
    (android.os.SystemClock.elapsedRealtime() - opened)
  private fun maximum() = preview.getLong("nowMs") + 7 * 24 * 3600000L
  private fun valid() = deadline?.let { remaining(it) > 0 && it.timeInMillis <= maximum() } ?: true
  private fun onceFor() = word("onceFor").replace("{agent}", preview.getString("agent"))

  private fun dp(n: Int) = (n * activity.resources.displayMetrics.density).toInt()
  private fun word(key: String) = words.getString(key)
  private fun <T : View> add(view: T): T {
    stack.addView(view, LinearLayout.LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.WRAP_CONTENT).apply {
      topMargin = dp(10)
    })
    return view
  }

  private fun line(text: String) = add(TextView(dialog.context).apply {
    if (Build.VERSION.SDK_INT >= 33 && word("language") == "ko") {
      textLocale = java.util.Locale.KOREAN
      lineBreakWordStyle = LineBreakConfig.LINE_BREAK_WORD_STYLE_PHRASE
    }
    this.text = text
    textSize = 15f
    setTextColor(Color.LTGRAY)
  })

  private fun button(text: String, action: () -> Unit) = add(Button(dialog.context).apply {
    this.text = text
    isAllCaps = false
    setOnClickListener { action() }
  })

  private fun field(hint: String, secure: Boolean) = add(object : EditText(dialog.context) {
    override fun onTextContextMenuItem(id: Int): Boolean =
      (!secure || id == android.R.id.paste || id == android.R.id.pasteAsPlainText) &&
        super.onTextContextMenuItem(id)
  }.apply {
    this.hint = hint
    isSingleLine = true
    isSaveEnabled = false
    isSaveFromParentEnabled = false
    if (Build.VERSION.SDK_INT >= 26) {
      importantForAutofill = View.IMPORTANT_FOR_AUTOFILL_NO_EXCLUDE_DESCENDANTS
      imeOptions = imeOptions or EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING
    }
    if (Build.VERSION.SDK_INT >= 29) importantForContentCapture = View.IMPORTANT_FOR_CONTENT_CAPTURE_NO_EXCLUDE_DESCENDANTS
    inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS or
      (if (secure) InputType.TYPE_TEXT_VARIATION_PASSWORD else InputType.TYPE_TEXT_VARIATION_NORMAL)
    isLongClickable = !secure
    setTextIsSelectable(false)
    filterTouchesWhenObscured = true
  })

  fun open() {
    dialog.requestWindowFeature(Window.FEATURE_NO_TITLE)
    val window = dialog.window
    window?.addFlags(FLAG_SECURE)
    window?.setBackgroundDrawable(ColorDrawable(Color.rgb(23, 23, 23)))
    window?.setGravity(Gravity.BOTTOM)
    stack.setPadding(dp(20), dp(12), dp(20), dp(16))
    dialog.setContentView(ScrollView(dialog.context).apply { addView(stack) })
    dialog.setOnDismissListener { cancel() }
    line(card?.optString("label", word("title")) ?: word("title")).apply {
      textSize = 22f
      setTextColor(Color.WHITE)
      setTypeface(typeface, Typeface.BOLD)
    }
    val computer = data.getString("computer")
    line(if (card == null) computer else preview.getString("agent") + " · " + computer)
    // Android 11 and older cannot reliably enforce secure windows across devices.
    val protected = Build.VERSION.SDK_INT >= 31 && window != null && window.attributes.flags and FLAG_SECURE != 0
    if (card == null || !protected) {
      line(if (!protected) word("unprotected") else when (preview.optString("reason")) {
        "permission_required" -> word("permission")
        "settled_card" -> word("settled")
        "no_room" -> word("full")
        else -> if (computer.isBlank()) word("elsewhereUnnamed") else word("elsewhere").replace("{computer}", computer)
      })
      button(word("close")) { cancel() }
    } else {
      if (card.has("command")) {
        line(card.getString("command")).apply { typeface = Typeface.MONOSPACE; setTextColor(Color.WHITE) }
        line(word("folder").replace("{folder}", card.getString("folder")))
        line(word("command").replace("{name}", card.getString("name")))
      } else {
        label = field(word("label"), false)
        line(word("visible"))
        if (!preview.getBoolean("until")) line(onceFor())
      }
      val choices = if (preview.getBoolean("until")) lifetime() else null
      value = field(word("placeholder"), true)
      val problem = line("").apply { visibility = View.GONE }
      val give = button(word("giveOnce")) { submit() }.apply {
        setTextColor(Color.BLACK)
        setBackgroundColor(Color.rgb(230, 230, 230))
        filterTouchesWhenObscured = true
        isEnabled = false
        alpha = 0.5f
      }
      val edited = object : TextWatcher {
        override fun beforeTextChanged(s: CharSequence?, start: Int, count: Int, after: Int) {}
        override fun onTextChanged(s: CharSequence?, start: Int, before: Int, count: Int) {}
        override fun afterTextChanged(s: Editable?) {
          val text = value?.text ?: return
          val issue = valueProblem(text)
          give.isEnabled = valid() && text.isNotEmpty() && issue == null && label?.text?.isBlank() != true
          give.alpha = if (give.isEnabled) 1f else 0.5f
          problem.text = issue?.let { word(it) }
          problem.visibility = if (issue == null) View.GONE else View.VISIBLE
        }
      }
      value?.addTextChangedListener(edited)
      label?.addTextChangedListener(edited)
      choices?.invoke(give) { edited.afterTextChanged(null) }
      button(word("cancel")) { cancel() }
    }
    dialog.show()
    window?.setLayout(LayoutParams.MATCH_PARENT, LayoutParams.WRAP_CONTENT)
  }

  private fun lifetime(): (Button, () -> Unit) -> Unit {
    line(word("restart"))
    val group = add(RadioGroup(dialog.context).apply { orientation = RadioGroup.HORIZONTAL })
    fun choice(key: String) = RadioButton(dialog.context).apply {
      id = View.generateViewId()
      text = word(key)
      group.addView(this)
    }
    choice("once").isChecked = true
    val timed = choice("until")
    val now = preview.getLong("nowMs")
    val maximum = maximum()
    val time = Calendar.getInstance().apply { timeInMillis = now / 60000 * 60000 + 3600000L }
    val date = button("") { }.apply { visibility = View.GONE }
    val scope = line(if (label == null) "" else onceFor())
    val locale = java.util.Locale.forLanguageTag(word("language"))
    val full = java.text.DateFormat.getDateTimeInstance(java.text.DateFormat.MEDIUM, java.text.DateFormat.SHORT, locale)
    val short = java.text.SimpleDateFormat(DateFormat.getBestDateTimePattern(locale, "MMMdjm"), locale)
    lateinit var refresh: Runnable
    date.setOnClickListener {
      picker = DatePickerDialog(dialog.context, { _, y, m, d ->
        picker = TimePickerDialog(dialog.context, { _, hour, minute ->
          time.set(y, m, d, hour, minute, 0)
          time.set(Calendar.MILLISECOND, 0)
          refresh.run()
        }, time.get(Calendar.HOUR_OF_DAY), time.get(Calendar.MINUTE), DateFormat.is24HourFormat(activity)).apply {
          window?.addFlags(FLAG_SECURE)
          show()
        }
      }, time.get(Calendar.YEAR), time.get(Calendar.MONTH), time.get(Calendar.DAY_OF_MONTH)).apply {
        datePicker.minDate = now
        datePicker.maxDate = maximum
        window?.addFlags(FLAG_SECURE)
        show()
      }
    }
    return { give, edited ->
      refresh = Runnable {
        date.removeCallbacks(refresh)
        val until = group.checkedRadioButtonId == timed.id
        deadline = if (until) time else null
        date.visibility = if (until) View.VISIBLE else View.GONE
        val left = remaining(time)
        date.text = full.format(time.time)
        scope.visibility = if (until || label != null) View.VISIBLE else View.GONE
        scope.text = when {
          !until -> onceFor()
          !valid() -> word("invalidTime")
          else -> word(if (label != null) "untilAny" else "untilFor")
            .replace("{time}", date.text.toString()).replace("{agent}", preview.getString("agent"))
        }
        if (until && left > 0) date.postDelayed(refresh, left)
        give.text = if (until && label != null) {
          val title = word("giveUntil").replace("{time}", short.format(time.time))
          if (give.paint.measureText(title) <= give.width - give.paddingLeft - give.paddingRight) title else word("giveUntilThen")
        } else word("giveOnce")
        edited()
      }
      group.setOnCheckedChangeListener { _, _ -> refresh.run() }
      give.addOnLayoutChangeListener { _, l, _, r, _, oldL, _, oldR, _ -> if (r - l != oldR - oldL) refresh.run() }
      dialog.setOnDismissListener { date.removeCallbacks(refresh); cancel() }
      refresh.run()
    }
  }

  // Count UTF-8 bytes directly in the editable field without copying it.
  private fun valueProblem(text: CharSequence): String? {
    if (text.isEmpty()) return null
    var bytes = 0
    var control = false
    var i = 0
    while (i < text.length) {
      val c = Character.codePointAt(text, i)
      if (c == 10 || c == 13 || c == 0x2028 || c == 0x2029) return "valueLines"
      if (Character.isISOControl(c)) control = true
      bytes += when {
        c <= 0x7f -> 1
        c <= 0x7ff -> 2
        c <= 0xffff -> 3
        else -> 4
      }
      i += Character.charCount(c)
    }
    return when {
      control -> "valueControl"
      bytes < 4 -> "valueShort"
      bytes > 4096 -> "valueLong"
      else -> null
    }
  }

  private fun submit() {
    val text = value?.text ?: return
    if (done || !valid() || text.isEmpty() || valueProblem(text) != null || label?.text?.isBlank() == true) return
    // Do not let an encoder grow its output and leave previous copies
    // behind. A too-long or malformed input is refused, never truncated.
    val encoded = ByteBuffer.allocate(4096)
    try {
      val result = Charsets.UTF_8.newEncoder().encode(CharBuffer.wrap(text), encoded, true)
      encoded.flip()
      if (!result.isUnderflow || encoded.remaining() < 4) return
      val bytes = ByteArray(encoded.remaining())
      try {
        encoded.get(bytes)
        text.clear()
        done = true
        finish(label?.text?.toString(), deadline?.timeInMillis ?: 0, bytes)
      } finally {
        bytes.fill(0)
        dialog.dismiss()
      }
    } finally {
      if (text.isNotEmpty()) text.clear()
      encoded.array().fill(0)
    }
  }

  fun cancel() {
    if (done) return
    done = true
    value?.text?.clear()
    picker?.dismiss()
    dialog.dismiss()
    finish(null, 0, null)
  }
}

package com.aethryonlabs.tervia

import android.app.Activity
import android.app.AlertDialog
import android.content.Intent
import android.content.res.ColorStateList
import android.content.res.Configuration
import android.graphics.Typeface
import android.graphics.drawable.RippleDrawable
import android.graphics.Color
import android.graphics.drawable.GradientDrawable
import android.media.projection.MediaProjectionManager
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.provider.Settings
import android.view.Gravity
import android.view.View
import android.webkit.*
import android.widget.*
import org.json.JSONObject
import java.net.HttpURLConnection
import java.net.URL
import kotlin.concurrent.thread

private const val AUS = "https://aus-update-server.anfat-ahmed.workers.dev"
private val DEFAULTS = mapOf("get_in_touch_url" to "https://aethryon-labs.sh010.workers.dev/", "support_url" to "https://aethryon-labs.sh010.workers.dev/support/")

class MainActivity : Activity() {
    private val prefs by lazy { getSharedPreferences("app", MODE_PRIVATE) }
    private var web: WebView? = null
    private var files: ValueCallback<Array<Uri>>? = null
    private fun dp(v: Int) = (v * resources.displayMetrics.density).toInt()
    private fun column() = LinearLayout(this).apply { orientation = LinearLayout.VERTICAL; setPadding(dp(20), dp(16), dp(20), dp(16)) }

    private fun label(text: String, size: Float = 15f) = TextView(this).apply { this.text = text; textSize = size; setPadding(0, dp(6), 0, dp(6)) }

    private fun button(text: String, accent: Boolean = false, action: () -> Unit) = Button(this).apply {
        this.text = text; isAllCaps = false
        if (accent) { background = GradientDrawable().apply { setColor(Color.rgb(21, 128, 240)); cornerRadius = dp(22).toFloat() }; setTextColor(Color.WHITE) }
        setOnClickListener { action() }
    }

    override fun onCreate(state: Bundle?) {
        super.onCreate(state)
        home()
        receive(intent)
        refreshLinks()
        if (!prefs.getBoolean("welcomed", false)) welcome()
        if (Build.VERSION.SDK_INT >= 33) requestPermissions(arrayOf("android.permission.POST_NOTIFICATIONS", "android.permission.RECORD_AUDIO"), 2)
    }

    private val dark get() = resources.configuration.uiMode and Configuration.UI_MODE_NIGHT_MASK == Configuration.UI_MODE_NIGHT_YES
    private val blue = Color.rgb(21, 128, 240)
    private val surface get() = Color.parseColor(if (dark) "#141B2A" else "#FFFFFF")
    private val backdrop get() = Color.parseColor(if (dark) "#0B101A" else "#EEF2F8")
    private val ink get() = Color.parseColor(if (dark) "#E9EDF6" else "#111A2C")
    private val faded get() = Color.parseColor(if (dark) "#93A0B8" else "#66728A")

    private fun round(color: Int, radius: Int) = GradientDrawable().apply { setColor(color); cornerRadius = dp(radius).toFloat() }

    private fun text(value: String, size: Float, color: Int = ink, bold: Boolean = false) = label(value, size).apply {
        setTextColor(color)
        if (bold) typeface = Typeface.create("sans-serif-medium", Typeface.NORMAL)
    }

    private fun pill(value: String, filled: Boolean, action: () -> Unit) = button(value) { action() }.apply {
        textSize = 15f; minHeight = dp(52); stateListAnimator = null
        background = RippleDrawable(ColorStateList.valueOf(0x33808080), round(if (filled) blue else backdrop, 14), null)
        setTextColor(if (filled) Color.WHITE else ink)
    }

    private fun card(page: LinearLayout, title: String, detail: String): LinearLayout {
        val box = column().apply { background = round(surface, 20); elevation = dp(2).toFloat() }
        box.addView(text(title, 18f, bold = true))
        box.addView(text(detail, 13f, faded))
        page.addView(box, LinearLayout.LayoutParams(-1, -2).apply { topMargin = dp(14) })
        return box
    }

    private fun LinearLayout.action(view: View) = addView(view, LinearLayout.LayoutParams(-1, -2).apply { topMargin = dp(10) })

    private fun home() {
        web?.destroy(); web = null
        window.statusBarColor = backdrop
        window.navigationBarColor = backdrop
        @Suppress("DEPRECATION")
        window.decorView.systemUiVisibility = if (dark) 0 else View.SYSTEM_UI_FLAG_LIGHT_STATUS_BAR
        actionBar?.hide()
        val page = column()
        val top = LinearLayout(this).apply { gravity = Gravity.CENTER_VERTICAL }
        top.addView(text("Tervia Connect", 24f, bold = true), LinearLayout.LayoutParams(0, -2, 1f))
        top.addView(pill("♥ Support", true) { open("support_url") }.apply { textSize = 13f; minHeight = dp(40); background = round(blue, 22) })
        top.addView(pill("⋮", false) { about() }.apply { contentDescription = "About"; background = round(surface, 22) },
            LinearLayout.LayoutParams(dp(48), -2).apply { leftMargin = dp(8) })
        page.addView(top)

        val control = card(page, "Control a device", "Connect to a computer or another phone")
        control.action(pill("Connect", true) { askLink() })

        val share = card(page, "Share this phone", "Let someone you trust see and control it")
        if (HostService.code.isEmpty()) share.action(pill("Start sharing", true) { share() })
        else {
            share.addView(text(HostService.code, 34f, bold = true).apply { letterSpacing = 0.15f; setTextIsSelectable(true) })
            share.addView(text(HostService.link, 13f, faded).apply { setTextIsSelectable(true) })
            share.action(pill("Send link and code", true) {
                startActivity(Intent.createChooser(Intent(Intent.ACTION_SEND).setType("text/plain").putExtra(Intent.EXTRA_TEXT, "${HostService.link}\nCode: ${HostService.code}"), null))
            })
            share.action(pill("Stop sharing", false) { stopService(Intent(this, HostService::class.java)); window.decorView.postDelayed({ home() }, 300) })
        }
        if (Touch.instance == null) share.action(pill("Allow remote touch", false) { startActivity(Intent(Settings.ACTION_ACCESSIBILITY_SETTINGS)) })

        val saved = card(page, "My devices", "Tap to connect, hold to remove")
        val devices = JSONObject(prefs.getString("devices", "{}")!!)
        for (name in devices.keys()) saved.action(pill(name, false) { connect(devices.getString(name)) }.apply {
            setOnLongClickListener { devices.remove(name); prefs.edit().putString("devices", devices.toString()).apply(); home(); true }
        })
        saved.action(pill("+ Save a device", false) { saveDevice() })

        setContentView(ScrollView(this).apply { setBackgroundColor(backdrop); fitsSystemWindows = true; isFillViewport = true; addView(page) })
    }

    override fun onResume() {
        super.onResume()
        if (web == null) home()
    }

    /** "Share to Tervia Connect" offers text or a file to the connected viewer. */
    private fun receive(intent: Intent) {
        if (intent.action != Intent.ACTION_SEND) return
        intent.getStringExtra(Intent.EXTRA_TEXT)?.let { getSharedPreferences("host", MODE_PRIVATE).edit().putString("shared", it).apply() }
        @Suppress("DEPRECATION") intent.getParcelableExtra<Uri>(Intent.EXTRA_STREAM)?.let { uri ->
            val name = (uri.lastPathSegment ?: "file").substringAfterLast('/').filter { it.isLetterOrDigit() || it in " ._-" }.take(100).ifEmpty { "file" }
            val folder = java.io.File(filesDir, "share").apply { mkdirs() }
            contentResolver.openInputStream(uri)?.use { input -> java.io.File(folder, name).outputStream().use { input.copyTo(it) } }
        }
        toast("Ready for the viewer: use Get from host or Host files")
    }

    private fun ask(title: String, value: String, done: (String) -> Unit) {
        val box = EditText(this).apply { setText(value); hint = "https://…"; setSingleLine() }
        AlertDialog.Builder(this).setTitle(title).setView(box).setPositiveButton("Continue") { _, _ ->
            val url = box.text.toString().trim()
            if (url.startsWith("https://")) done(url) else toast("Enter an https:// link")
        }.setNegativeButton("Cancel", null).show()
    }

    private fun askLink() = ask("Link shown on the other device", prefs.getString("link", BuildConfig.CLOUD)!!) { url ->
        prefs.edit().putString("link", url).apply()
        connect(url)
    }

    private fun saveDevice() = ask("Link of the device (hold a saved device to remove it)", prefs.getString("link", "")!!) { url ->
        val box = EditText(this).apply { hint = "Name"; setSingleLine() }
        AlertDialog.Builder(this).setTitle("Name this device").setView(box).setPositiveButton("Save") { _, _ ->
            val devices = JSONObject(prefs.getString("devices", "{}")!!)
            devices.put(box.text.toString().trim().ifEmpty { Uri.parse(url).host!! }, url)
            prefs.edit().putString("devices", devices.toString()).apply()
            home()
        }.show()
    }

    private fun connect(url: String) {
        val view = WebView(this)
        val host = Uri.parse(url).host
        view.settings.javaScriptEnabled = true
        view.settings.domStorageEnabled = true
        view.settings.mediaPlaybackRequiresUserGesture = false
        view.fitsSystemWindows = true
        view.webViewClient = object : WebViewClient() {
            override fun shouldOverrideUrlLoading(v: WebView, request: WebResourceRequest): Boolean {
                if (request.url.host == host) return false
                browse(request.url.toString())
                return true
            }
        }
        view.webChromeClient = object : WebChromeClient() {
            override fun onShowFileChooser(v: WebView, callback: ValueCallback<Array<Uri>>, params: FileChooserParams): Boolean {
                files?.onReceiveValue(null); files = callback
                startActivityForResult(params.createIntent(), 3)
                return true
            }
        }
        view.loadUrl(url)
        web = view
        setContentView(view)
    }

    private fun share() {
        val start = {
            @Suppress("DEPRECATION")
            startActivityForResult(getSystemService(MediaProjectionManager::class.java).createScreenCaptureIntent(), 1)
        }
        if (BuildConfig.CLOUD.isNotEmpty()) start()
        else ask("Your Tervia Cloud address", prefs.getString("cloud", "")!!) { prefs.edit().putString("cloud", it).apply(); start() }
    }

    @Deprecated("Deprecated in Java")
    override fun onActivityResult(request: Int, result: Int, data: Intent?) {
        if (request == 3) { files?.onReceiveValue(WebChromeClient.FileChooserParams.parseResult(result, data)); files = null }
        if (request == 1 && result == RESULT_OK && data != null) {
            startForegroundService(Intent(this, HostService::class.java).putExtra("result", result).putExtra("data", data)
                .putExtra("cloud", BuildConfig.CLOUD.ifEmpty { prefs.getString("cloud", "")!! }))
            window.decorView.postDelayed({ home() }, 800)
        }
    }

    @Deprecated("Deprecated in Java")
    override fun onBackPressed() {
        @Suppress("DEPRECATION")
        if (web != null) home() else super.onBackPressed()
    }

    private fun toast(text: String) = Toast.makeText(this, text, Toast.LENGTH_LONG).show()
    private fun browse(url: String) = try { startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(url))) } catch (e: Exception) { toast("No browser found") }
    private fun safe(url: String) = Uri.parse(url).let { it.scheme == "https" && it.userInfo == null && it.host?.contains('.') == true }
    private fun open(key: String) = browse(prefs.getString(key, DEFAULTS[key])!!)

    private fun refreshLinks() {
        if (System.currentTimeMillis() - prefs.getLong("checked", 0) < 6 * 3600_000) return
        thread {
            try {
                val c = URL("$AUS/v1/links").openConnection() as HttpURLConnection
                c.connectTimeout = 8000; c.readTimeout = 8000
                val body = c.inputStream.bufferedReader().use { r -> val b = CharArray(8193); var n = 0; while (n < b.size) { val got = r.read(b, n, b.size - n); if (got < 0) break; n += got }; String(b, 0, n) }
                val doc = JSONObject(body)
                val links = doc.getJSONObject("links")
                val version = doc.getInt("config_version")
                if (body.length <= 8192 && doc.getInt("schema_version") == 1 && version >= maxOf(1, prefs.getInt("version", 1)) && DEFAULTS.keys.all { safe(links.getString(it)) }) {
                    val edit = prefs.edit().putInt("version", version).putLong("checked", System.currentTimeMillis())
                    DEFAULTS.keys.forEach { edit.putString(it, links.getString(it)) }
                    edit.apply()
                }
            } catch (e: Exception) { /* keep cached or default links */ }
        }
    }

    private fun credits(box: LinearLayout) {
        box.addView(ImageView(this).apply { setImageResource(R.drawable.logo); adjustViewBounds = true; maxHeight = dp(130); contentDescription = "Aethryon Labs logo" })
        for ((title, name) in listOf("DEVELOPED BY" to "Aethryon Labs", "DEVELOPER" to "Md. Shakil Hossain", "VERSION" to BuildConfig.VERSION_NAME)) {
            box.addView(label(title, 11f).apply { gravity = Gravity.CENTER; alpha = 0.6f; setPadding(0, dp(10), 0, 0) })
            box.addView(label(name).apply { gravity = Gravity.CENTER; setPadding(0, 0, 0, 0) })
        }
    }

    private fun welcome() {
        val box = column()
        box.addView(label("Thank You for Choosing Our App", 18f))
        box.addView(label("We're delighted to have you here! We hope you enjoy using the app and find it helpful. Your experience matters to us, and we'd love to hear your thoughts after you've had a chance to explore it."))
        credits(box)
        AlertDialog.Builder(this).setTitle("Welcome!").setView(ScrollView(this).apply { addView(box) }).setPositiveButton("Get Started", null)
            .setOnDismissListener { prefs.edit().putBoolean("welcomed", true).apply() }.show()
    }

    private fun about() {
        val box = column()
        credits(box)
        box.addView(button("Get In Touch") { open("get_in_touch_url") })
        box.addView(button("Support") { open("support_url") })
        box.addView(button("Feedback") { feedback() })
        box.addView(button("Source code (AGPL-3.0)") { browse("https://github.com/${BuildConfig.REPO}") })
        AlertDialog.Builder(this).setView(ScrollView(this).apply { addView(box) }).setNegativeButton("Close", null).show()
    }

    private fun feedback() {
        val box = column()
        val category = Spinner(this).apply { adapter = ArrayAdapter(this@MainActivity, android.R.layout.simple_spinner_dropdown_item, listOf("general", "bug", "idea", "praise", "other")) }
        val message = EditText(this).apply { hint = "Message (3–2000 characters)"; minLines = 4 }
        val contact = EditText(this).apply { hint = "Contact (optional)" }
        listOf<View>(category, message, contact).forEach { box.addView(it) }
        val dialog = AlertDialog.Builder(this).setTitle("Feedback").setView(box).setPositiveButton("Send", null).setNegativeButton("Close", null).show()
        // Set after show() so that a failed send keeps the dialog and the text.
        dialog.getButton(AlertDialog.BUTTON_POSITIVE).setOnClickListener {
            val text = message.text.toString().trim()
            if (text.length !in 3..2000) { toast("Write 3 to 2000 characters"); return@setOnClickListener }
            val body = JSONObject(mapOf("source" to "com.aethryonlabs.terviaconnect", "message" to text, "category" to category.selectedItem.toString(),
                "contact" to contact.text.toString(), "appVersion" to BuildConfig.VERSION_NAME, "platform" to "android", "website" to "")).toString()
            thread {
                val status = try {
                    val c = URL("$AUS/v1/feedback").openConnection() as HttpURLConnection
                    c.requestMethod = "POST"; c.doOutput = true; c.connectTimeout = 8000; c.readTimeout = 8000
                    c.setRequestProperty("Content-Type", "application/json")
                    c.outputStream.use { it.write(body.toByteArray()) }
                    c.responseCode
                } catch (e: Exception) { 0 }
                runOnUiThread {
                    if (status == 202) { toast("ধন্যবাদ! Thank you."); dialog.dismiss() }
                    else toast(if (status == 429) "Too many messages. Wait a minute." else "Not sent. Please try again.")
                }
            }
        }
    }
}

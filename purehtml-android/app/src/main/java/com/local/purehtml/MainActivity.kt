package com.local.purehtml

import android.Manifest
import android.annotation.SuppressLint
import android.content.Intent
import android.content.res.ColorStateList
import android.content.pm.PackageManager
import android.graphics.Color
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.text.TextUtils
import android.text.format.DateUtils
import android.util.TypedValue
import android.view.Gravity
import android.view.View
import android.view.ViewGroup
import android.view.WindowManager
import android.webkit.WebChromeClient
import android.webkit.CookieManager
import android.webkit.GeolocationPermissions
import android.webkit.WebSettings
import android.webkit.WebView
import android.webkit.WebViewClient
import android.webkit.WebResourceError
import android.webkit.WebResourceRequest
import android.widget.FrameLayout
import android.widget.ImageButton
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.ProgressBar
import android.widget.ScrollView
import android.widget.TextView
import android.widget.Toast
import androidx.activity.ComponentActivity
import androidx.activity.OnBackPressedCallback
import androidx.activity.result.contract.ActivityResultContracts
import androidx.core.content.ContextCompat
import androidx.core.view.ViewCompat
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import androidx.core.view.updatePadding
import java.io.File
import java.io.FileInputStream
import java.util.Locale

class MainActivity : ComponentActivity() {

    private lateinit var root: FrameLayout
    private lateinit var webContainer: FrameLayout
    private lateinit var webView: WebView

    private lateinit var welcomeScroll: ScrollView
    private lateinit var recentLabel: TextView
    private lateinit var recentContainer: LinearLayout

    private lateinit var pill: LinearLayout
    private lateinit var menuButton: ImageButton
    private lateinit var zoomLabel: TextView
    private lateinit var topShade: View
    private lateinit var loadingOverlay: FrameLayout

    private lateinit var recentStore: RecentFilesStore

    private var pageZoom = 0.75
    private var controlsVisible = false
    private var lastScrollY = 0
    private var pendingGeoOrigin: String? = null
    private var pendingGeoCallback: GeolocationPermissions.Callback? = null

    private val openFileLauncher =
        registerForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
            if (uri != null) {
                persistPermission(uri)
                if (!openUri(uri)) {
                    Toast.makeText(this, "Couldn't open file", Toast.LENGTH_SHORT).show()
                }
            }
        }

    private val locationPermissionLauncher =
        registerForActivityResult(ActivityResultContracts.RequestMultiplePermissions()) { results ->
            val granted = results[Manifest.permission.ACCESS_FINE_LOCATION] == true ||
                results[Manifest.permission.ACCESS_COARSE_LOCATION] == true
            val origin = pendingGeoOrigin
            val callback = pendingGeoCallback
            pendingGeoOrigin = null
            pendingGeoCallback = null
            if (origin != null && callback != null) {
                callback.invoke(origin, granted, false)
            }
        }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)

        WindowCompat.setDecorFitsSystemWindows(window, false)
        window.statusBarColor = Color.TRANSPARENT
        window.navigationBarColor = Color.TRANSPARENT
        window.decorView.setBackgroundColor(Color.parseColor("#0F172A"))
        WindowInsetsControllerCompat(window, window.decorView).isAppearanceLightStatusBars = false
        WindowInsetsControllerCompat(window, window.decorView).isAppearanceLightNavigationBars = false
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            window.isStatusBarContrastEnforced = false
            window.isNavigationBarContrastEnforced = false
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
            window.attributes = window.attributes.apply {
                layoutInDisplayCutoutMode = WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES
            }
        }

        pageZoom = getSharedPreferences("purehtml", MODE_PRIVATE)
            .getFloat("savedPageZoom", 0.75f).toDouble()
        recentStore = RecentFilesStore(this)

        // Use the system WebView cookie store and allow cookies for file:// pages too.
        CookieManager.setAcceptFileSchemeCookies(true)
        CookieManager.getInstance().setAcceptCookie(true)

        buildUi()
        setupInsets()

        onBackPressedDispatcher.addCallback(this, object : OnBackPressedCallback(true) {
            override fun handleOnBackPressed() {
                when {
                    controlsVisible -> showControls(false)
                    webContainer.visibility == View.VISIBLE && webView.canGoBack() -> webView.goBack()
                    webContainer.visibility == View.VISIBLE -> closeViewer()
                    else -> {
                        isEnabled = false
                        onBackPressedDispatcher.onBackPressed()
                    }
                }
            }
        })

        handleIntent(intent)
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        handleIntent(intent)
    }

    override fun onResume() {
        super.onResume()
        recentStore.pruneInvalid()
        if (welcomeScroll.visibility == View.VISIBLE) {
            renderRecents()
        }
    }

    override fun onPause() {
        super.onPause()
        // Persist the system WebView cookie store to disk.
        CookieManager.getInstance().flush()
    }

    // ---------- UI construction ----------

    @SuppressLint("SetJavaScriptEnabled")
    private fun buildUi() {
        root = FrameLayout(this).apply { setBackgroundColor(Color.parseColor("#0F172A")) }
        setContentView(root)

        webContainer = FrameLayout(this).apply { setBackgroundColor(Color.BLACK) }
        root.addView(webContainer, FrameLayout.LayoutParams(MATCH_PARENT, MATCH_PARENT))

        webView = WebView(this)
        webContainer.addView(webView, FrameLayout.LayoutParams(MATCH_PARENT, MATCH_PARENT))
        val cookieManager = CookieManager.getInstance()
        cookieManager.setAcceptCookie(true)
        cookieManager.setAcceptThirdPartyCookies(webView, true)
        configureWebView()
        webContainer.visibility = View.GONE

        buildWelcome()
        buildControls()

        loadingOverlay = FrameLayout(this).apply { setBackgroundColor(Color.BLACK) }
        val loadingBox = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            gravity = Gravity.CENTER
        }
        val loadingBar = ProgressBar(this, null, android.R.attr.progressBarStyleLarge).apply {
            indeterminateTintList = ColorStateList.valueOf(Color.WHITE)
        }
        val loadingLabel = makeText("Loading…", 13f, 0xB3FFFFFF.toInt(), gravity = Gravity.CENTER).apply {
            setPadding(0, dp(12), 0, 0)
        }
        loadingBox.addView(loadingBar)
        loadingBox.addView(loadingLabel)
        loadingOverlay.addView(
            loadingBox,
            FrameLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT, Gravity.CENTER)
        )
        root.addView(loadingOverlay, FrameLayout.LayoutParams(MATCH_PARENT, MATCH_PARENT))
        loadingOverlay.visibility = View.GONE

        topShade = View(this).apply { setBackgroundColor(Color.parseColor("#0F172A")) }
        root.addView(
            topShade,
            FrameLayout.LayoutParams(MATCH_PARENT, 0, Gravity.TOP)
        )
    }

    private fun buildWelcome() {
        welcomeScroll = ScrollView(this).apply {
            isFillViewport = true
            clipToPadding = false
            background = GradientDrawable(
                GradientDrawable.Orientation.TOP_BOTTOM,
                intArrayOf(Color.parseColor("#0D1426"), Color.parseColor("#141F3D"))
            )
        }
        root.addView(welcomeScroll, FrameLayout.LayoutParams(MATCH_PARENT, MATCH_PARENT))

        val content = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            gravity = Gravity.CENTER_HORIZONTAL
            setPadding(dp(28), dp(48), dp(28), dp(28))
        }
        welcomeScroll.addView(content, FrameLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT))

        val iconView = ImageView(this).apply {
            setImageResource(R.mipmap.ic_launcher)
            scaleType = ImageView.ScaleType.FIT_CENTER
            background = roundedDrawable(Color.parseColor("#111A30"), 24f, 0x33FFFFFF.toInt(), 1f)
            clipToOutline = true
        }
        content.addView(iconView, llParams(dp(104), dp(104)))

        val title = makeText("PureHTML", 34f, Color.WHITE, bold = true)
        content.addView(title, llParams(WRAP_CONTENT, WRAP_CONTENT, top = 22))

        val tagline = makeText(
            "Open single-file HTML artifacts full screen,\nwith everything interactive.",
            14f,
            0xA6FFFFFF.toInt(),
            gravity = Gravity.CENTER
        )
        content.addView(tagline, llParams(WRAP_CONTENT, WRAP_CONTENT, top = 8))

        val version = makeText(versionText(), 11f, 0x8CFFFFFF.toInt(), mono = true).apply {
            setPadding(dp(10), dp(5), dp(10), dp(5))
            background = roundedDrawable(0x14FFFFFF.toInt(), 11f, 0x1FFFFFFF.toInt(), 1f)
        }
        content.addView(version, llParams(WRAP_CONTENT, WRAP_CONTENT, top = 14))

        recentLabel = makeText("RECENT", 11f, 0x73FFFFFF.toInt(), bold = true).apply {
            letterSpacing = 0.12f
        }
        content.addView(recentLabel, llParams(WRAP_CONTENT, WRAP_CONTENT, top = 32))

        recentContainer = LinearLayout(this).apply { orientation = LinearLayout.VERTICAL }
        content.addView(recentContainer, llParams(MATCH_PARENT, WRAP_CONTENT, top = 8))

        val openButton = TextView(this).apply {
            text = "Open HTML File"
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 16f)
            setTextColor(Color.WHITE)
            typeface = Typeface.DEFAULT_BOLD
            gravity = Gravity.CENTER
            setPadding(dp(16), dp(15), dp(16), dp(15))
            setCompoundDrawablesWithIntrinsicBounds(R.drawable.ic_folder, 0, 0, 0)
            compoundDrawablePadding = dp(10)
            background = GradientDrawable(
                GradientDrawable.Orientation.TOP_BOTTOM,
                intArrayOf(Color.parseColor("#FA7317"), Color.parseColor("#E6500A"))
            ).apply { cornerRadius = dp(16).toFloat() }
            isClickable = true
            isFocusable = true
            setOnClickListener { launchFilePicker() }
        }
        content.addView(openButton, llParams(MATCH_PARENT, WRAP_CONTENT, top = 26))

        val hint = makeText(
            "Or share any .html file to PureHTML from the Files app.",
            13f,
            0x8CFFFFFF.toInt(),
            gravity = Gravity.CENTER
        )
        content.addView(hint, llParams(WRAP_CONTENT, WRAP_CONTENT, top = 14))

        renderRecents()
    }

    private fun buildControls() {
        pill = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setPadding(dp(10), 0, dp(10), 0)
            background = roundedDrawable(0xCC1A2238.toInt(), 18f, 0x33FFFFFF.toInt(), 1f)
            elevation = dp(8).toFloat()
        }
        pill.addView(iconButton(R.drawable.ic_close, "Close") { closeViewer() })
        pill.addView(iconButton(R.drawable.ic_folder, "Open file") { launchFilePicker() })
        pill.addView(divider())
        pill.addView(iconButton(R.drawable.ic_remove, "Zoom out") { setZoom(pageZoom - 0.05) })

        zoomLabel = makeText(percent(pageZoom), 11f, Color.WHITE, mono = true, gravity = Gravity.CENTER).apply {
            minimumWidth = dp(40)
        }
        pill.addView(zoomLabel, LinearLayout.LayoutParams(dp(40), MATCH_PARENT))

        pill.addView(iconButton(R.drawable.ic_add, "Zoom in") { setZoom(pageZoom + 0.05) })
        pill.addView(divider())
        pill.addView(iconButton(R.drawable.ic_eye_off, "Hide controls") { showControls(false) })

        root.addView(
            pill,
            FrameLayout.LayoutParams(WRAP_CONTENT, dp(36), Gravity.BOTTOM or Gravity.CENTER_HORIZONTAL).apply {
                bottomMargin = dp(12)
            }
        )
        pill.visibility = View.GONE

        menuButton = ImageButton(this).apply {
            setImageResource(R.drawable.ic_menu)
            background = ovalDrawable(0xCC1A2238.toInt(), 0x33FFFFFF.toInt())
            contentDescription = "Show controls"
            elevation = dp(6).toFloat()
            setOnClickListener { showControls(true) }
        }
        root.addView(
            menuButton,
            FrameLayout.LayoutParams(dp(36), dp(36), Gravity.BOTTOM or Gravity.END).apply {
                rightMargin = dp(16)
                bottomMargin = dp(12)
            }
        )
        menuButton.visibility = View.GONE
    }

    private fun setupInsets() {
        ViewCompat.setOnApplyWindowInsetsListener(root) { _, insets ->
            val bars = insets.getInsets(
                WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.displayCutout()
            )
            webContainer.updatePadding(top = bars.top, bottom = bars.bottom)
            welcomeScroll.updatePadding(top = bars.top, bottom = bars.bottom)

            val menuLp = menuButton.layoutParams as FrameLayout.LayoutParams
            menuLp.bottomMargin = dp(12) + bars.bottom
            menuLp.rightMargin = dp(16) + bars.right
            menuButton.layoutParams = menuLp

            val pillLp = pill.layoutParams as FrameLayout.LayoutParams
            pillLp.bottomMargin = dp(12) + bars.bottom
            pill.layoutParams = pillLp

            val shadeLp = topShade.layoutParams as FrameLayout.LayoutParams
            shadeLp.height = bars.top
            topShade.layoutParams = shadeLp

            insets
        }
        ViewCompat.requestApplyInsets(root)
    }

    private fun renderRecents() {
        recentContainer.removeAllViews()
        val items = recentStore.items.take(4)
        val hasItems = items.isNotEmpty()
        recentLabel.visibility = if (hasItems) View.VISIBLE else View.GONE
        recentContainer.visibility = if (hasItems) View.VISIBLE else View.GONE
        for (item in items) {
            recentContainer.addView(buildRecentRow(item))
        }
    }

    private fun buildRecentRow(item: RecentFilesStore.Item): View {
        val row = LinearLayout(this).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setPadding(dp(10), dp(8), dp(10), dp(8))
            background = roundedDrawable(0x12FFFFFF.toInt(), 12f, 0x14FFFFFF.toInt(), 1f)
            isClickable = true
            setOnClickListener { openRecent(item) }
        }

        val icon = ImageView(this).apply {
            setImageResource(R.drawable.ic_doc)
            imageTintList = ColorStateList.valueOf(Color.parseColor("#FA7317"))
        }
        row.addView(icon, LinearLayout.LayoutParams(dp(20), dp(20)).apply { rightMargin = dp(12) })

        val texts = LinearLayout(this).apply { orientation = LinearLayout.VERTICAL }
        val name = makeText(item.name.ifEmpty { "Untitled.html" }, 14f, Color.WHITE).apply {
            maxLines = 1
            ellipsize = TextUtils.TruncateAt.END
        }
        val time = makeText(
            DateUtils.getRelativeTimeSpanString(
                item.openedAt, System.currentTimeMillis(), DateUtils.MINUTE_IN_MILLIS
            ).toString(),
            11f,
            0x73FFFFFF.toInt()
        )
        texts.addView(name)
        texts.addView(time)
        row.addView(texts, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))

        val chevron = makeText("\u203A", 18f, 0x4DFFFFFF.toInt())
        row.addView(chevron)

        row.layoutParams = LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply {
            bottomMargin = dp(8)
        }
        return row
    }

    // ---------- WebView ----------

    @SuppressLint("SetJavaScriptEnabled")
    @Suppress("DEPRECATION")
    private fun configureWebView() {
        webView.setBackgroundColor(Color.BLACK)
        val settings = webView.settings
        settings.javaScriptEnabled = true
        settings.domStorageEnabled = true
        settings.allowFileAccess = true
        settings.allowContentAccess = true
        settings.loadWithOverviewMode = true
        settings.useWideViewPort = true
        settings.javaScriptCanOpenWindowsAutomatically = true
        settings.mediaPlaybackRequiresUserGesture = false
        settings.mixedContentMode = WebSettings.MIXED_CONTENT_ALWAYS_ALLOW
        settings.cacheMode = WebSettings.LOAD_DEFAULT
        settings.databaseEnabled = true
        settings.setGeolocationEnabled(true)
        settings.allowFileAccessFromFileURLs = true
        settings.allowUniversalAccessFromFileURLs = true

        webView.webChromeClient = object : WebChromeClient() {
            override fun onGeolocationPermissionsShowPrompt(
                origin: String?,
                callback: GeolocationPermissions.Callback?
            ) {
                if (origin == null || callback == null) return
                if (hasLocationPermission()) {
                    callback.invoke(origin, true, false)
                } else {
                    pendingGeoOrigin = origin
                    pendingGeoCallback = callback
                    locationPermissionLauncher.launch(
                        arrayOf(
                            Manifest.permission.ACCESS_FINE_LOCATION,
                            Manifest.permission.ACCESS_COARSE_LOCATION
                        )
                    )
                }
            }

            override fun onGeolocationPermissionsHidePrompt() {
                pendingGeoOrigin = null
                pendingGeoCallback = null
            }
        }
        webView.webViewClient = object : WebViewClient() {
            override fun onPageCommitVisible(view: WebView?, url: String?) {
                loadingOverlay.visibility = View.GONE
                applyInjectedStyles()
            }

            override fun onPageFinished(view: WebView?, url: String?) {
                loadingOverlay.visibility = View.GONE
                injectViewportMeta()
                applyInjectedStyles()
                view?.postDelayed({ applyInjectedStyles() }, 150)
                CookieManager.getInstance().flush()
            }

            override fun onReceivedError(
                view: WebView?,
                request: WebResourceRequest?,
                error: WebResourceError?
            ) {
                if (request?.isForMainFrame == true) {
                    loadingOverlay.visibility = View.GONE
                }
            }
        }

        webView.setOnScrollChangeListener { _, _, scrollY, _, _ ->
            if (controlsVisible && scrollY > lastScrollY + dp(24)) {
                showControls(false)
            }
            lastScrollY = scrollY
        }
    }

    private fun injectViewportMeta() {
        val js = "(function(){if(!document.querySelector('meta[name=\"viewport\"]')){" +
            "var m=document.createElement('meta');m.setAttribute('name','viewport');" +
            "m.setAttribute('content','width=device-width, initial-scale=1.0, viewport-fit=cover');" +
            "(document.head||document.documentElement).appendChild(m);}})();"
        webView.evaluateJavascript(js, null)
    }

    private fun hasLocationPermission(): Boolean {
        return ContextCompat.checkSelfPermission(this, Manifest.permission.ACCESS_FINE_LOCATION) ==
            PackageManager.PERMISSION_GRANTED ||
            ContextCompat.checkSelfPermission(this, Manifest.permission.ACCESS_COARSE_LOCATION) ==
            PackageManager.PERMISSION_GRANTED
    }

    private fun applyInjectedStyles() {
        if (webContainer.visibility != View.VISIBLE) return
        val zoom = String.format(Locale.US, "%.2f", pageZoom)
        val js = "(function(){var st=document.getElementById('purehtml-zoom-style');" +
            "if(!st){st=document.createElement('style');st.id='purehtml-zoom-style';" +
            "(document.head||document.documentElement).appendChild(st);}" +
            "st.textContent='html { zoom: $zoom !important; }';})();"
        webView.evaluateJavascript(js, null)
    }

    // ---------- File handling ----------

    private fun launchFilePicker() {
        openFileLauncher.launch(arrayOf("text/html", "text/plain", "application/xhtml+xml"))
    }

    private fun persistPermission(uri: Uri) {
        if (uri.scheme != "content") return
        try {
            contentResolver.takePersistableUriPermission(uri, Intent.FLAG_GRANT_READ_URI_PERMISSION)
        } catch (_: SecurityException) {
        }
    }

    @Suppress("DEPRECATION")
    private fun handleIntent(intent: Intent?) {
        if (intent == null) return
        when (intent.action) {
            Intent.ACTION_VIEW -> {
                val data = intent.data ?: return
                persistPermission(data)
                if (!openUri(data)) {
                    Toast.makeText(this, "Couldn't open file", Toast.LENGTH_SHORT).show()
                }
            }
            Intent.ACTION_SEND -> {
                val stream: Uri? = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                    intent.getParcelableExtra(Intent.EXTRA_STREAM, Uri::class.java)
                } else {
                    intent.getParcelableExtra(Intent.EXTRA_STREAM) as? Uri
                }
                if (stream != null) {
                    persistPermission(stream)
                    if (!openUri(stream)) {
                        Toast.makeText(this, "Couldn't open file", Toast.LENGTH_SHORT).show()
                    }
                }
            }
        }
    }

    private fun readText(uri: Uri): String? {
        return try {
            val input = if (uri.scheme == "file") {
                val path = uri.path ?: return null
                FileInputStream(File(path))
            } else {
                contentResolver.openInputStream(uri) ?: return null
            }
            input.bufferedReader(Charsets.UTF_8).use { it.readText() }
        } catch (_: Exception) {
            null
        }
    }

    private fun openUri(uri: Uri): Boolean {
        val html = readText(uri) ?: return false
        recentStore.add(uri, recentStore.queryDisplayName(uri))
        showViewer()

        val baseUrl = if (uri.scheme == "file") {
            val path = uri.path
            val parent = if (path != null) File(path).parentFile else null
            if (parent != null) Uri.fromFile(parent).toString() else null
        } else {
            // A file:// base gives content-URI pages a potentially trustworthy origin
            // so secure-context APIs such as navigator.geolocation are available.
            "file:///android_asset/"
        }
        webView.loadDataWithBaseURL(baseUrl, html, "text/html", "UTF-8", null)
        return true
    }

    private fun openRecent(item: RecentFilesStore.Item) {
        val uri = recentStore.resolve(item)
        if (uri == null) {
            recentStore.remove(item)
            renderRecents()
            return
        }
        if (openUri(uri)) {
            renderRecents()
        } else {
            recentStore.remove(item)
            renderRecents()
            Toast.makeText(this, "Couldn't open file", Toast.LENGTH_SHORT).show()
        }
    }

    private fun showViewer() {
        welcomeScroll.visibility = View.GONE
        webContainer.visibility = View.VISIBLE
        loadingOverlay.visibility = View.VISIBLE
        controlsVisible = false
        pill.visibility = View.GONE
        menuButton.visibility = View.VISIBLE
        lastScrollY = 0
        webView.scrollTo(0, 0)
    }

    private fun closeViewer() {
        webView.stopLoading()
        webView.loadUrl("about:blank")
        webContainer.visibility = View.GONE
        loadingOverlay.visibility = View.GONE
        welcomeScroll.visibility = View.VISIBLE
        controlsVisible = false
        pill.visibility = View.GONE
        menuButton.visibility = View.GONE
        recentStore.pruneInvalid()
        renderRecents()
    }

    // ---------- Controls ----------

    private fun showControls(visible: Boolean) {
        controlsVisible = visible
        if (webContainer.visibility != View.VISIBLE) {
            pill.visibility = View.GONE
            menuButton.visibility = View.GONE
            return
        }
        pill.visibility = if (visible) View.VISIBLE else View.GONE
        menuButton.visibility = if (visible) View.GONE else View.VISIBLE
        if (visible) {
            lastScrollY = webView.scrollY
        }
    }

    private fun setZoom(value: Double) {
        pageZoom = value.coerceIn(0.25, 3.0)
        getSharedPreferences("purehtml", MODE_PRIVATE).edit()
            .putFloat("savedPageZoom", pageZoom.toFloat())
            .apply()
        zoomLabel.text = percent(pageZoom)
        applyInjectedStyles()
    }

    private fun percent(value: Double): String = "${Math.round(value * 100)}%"

    @Suppress("DEPRECATION")
    private fun versionText(): String {
        return try {
            val info = packageManager.getPackageInfo(packageName, 0)
            val code = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
                info.longVersionCode
            } else {
                info.versionCode.toLong()
            }
            "Version ${info.versionName} ($code)"
        } catch (_: Exception) {
            "Version 1.0"
        }
    }

    // ---------- Small helpers ----------

    private fun dp(value: Int): Int = (value * resources.displayMetrics.density).toInt()

    private fun makeText(
        text: String,
        sizeSp: Float,
        color: Int,
        bold: Boolean = false,
        mono: Boolean = false,
        gravity: Int = Gravity.START
    ): TextView {
        return TextView(this).apply {
            this.text = text
            setTextSize(TypedValue.COMPLEX_UNIT_SP, sizeSp)
            setTextColor(color)
            this.gravity = gravity
            typeface = when {
                mono -> Typeface.MONOSPACE
                bold -> Typeface.DEFAULT_BOLD
                else -> Typeface.DEFAULT
            }
        }
    }

    private fun llParams(width: Int, height: Int, top: Int = 0, bottom: Int = 0): LinearLayout.LayoutParams {
        return LinearLayout.LayoutParams(width, height).apply {
            topMargin = dp(top)
            bottomMargin = dp(bottom)
        }
    }

    private fun iconButton(icon: Int, description: String, onClick: () -> Unit): ImageButton {
        val button = ImageButton(this).apply {
            setImageResource(icon)
            contentDescription = description
            setBackgroundColor(Color.TRANSPARENT)
            scaleType = ImageView.ScaleType.CENTER_INSIDE
            setPadding(0, 0, 0, 0)
            setOnClickListener { onClick() }
        }
        button.layoutParams = LinearLayout.LayoutParams(dp(28), MATCH_PARENT)
        return button
    }

    private fun divider(): View {
        return View(this).apply {
            setBackgroundColor(0x33FFFFFF.toInt())
            layoutParams = LinearLayout.LayoutParams(dp(1), dp(14)).apply {
                leftMargin = dp(3)
                rightMargin = dp(3)
            }
        }
    }

    private fun roundedDrawable(
        color: Int,
        radiusDp: Float,
        strokeColor: Int = 0,
        strokeWidthDp: Float = 0f
    ): GradientDrawable {
        return GradientDrawable().apply {
            shape = GradientDrawable.RECTANGLE
            cornerRadius = dp(radiusDp.toInt()).toFloat()
            setColor(color)
            if (strokeColor != 0 && strokeWidthDp > 0f) {
                setStroke(dp(strokeWidthDp.toInt().coerceAtLeast(1)), strokeColor)
            }
        }
    }

    private fun ovalDrawable(color: Int, strokeColor: Int): GradientDrawable {
        return GradientDrawable().apply {
            shape = GradientDrawable.OVAL
            setColor(color)
            setStroke(dp(1), strokeColor)
        }
    }

    companion object {
        private val MATCH_PARENT = ViewGroup.LayoutParams.MATCH_PARENT
        private val WRAP_CONTENT = ViewGroup.LayoutParams.WRAP_CONTENT
    }
}

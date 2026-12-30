package com.aethryonlabs.tervia

import android.app.*
import android.media.AudioAttributes
import android.media.AudioFormat
import android.media.AudioPlaybackCaptureConfiguration
import android.media.AudioRecord
import android.content.ClipData
import android.content.ClipboardManager
import android.content.ContentValues
import android.provider.MediaStore
import android.content.Intent
import android.content.pm.ServiceInfo
import android.graphics.Bitmap
import android.graphics.PixelFormat
import android.hardware.display.DisplayManager
import android.media.ImageReader
import android.media.projection.MediaProjection
import android.media.projection.MediaProjectionManager
import android.os.*
import android.util.DisplayMetrics
import android.view.WindowManager
import java.io.ByteArrayOutputStream
import java.io.DataOutputStream
import java.net.SocketTimeoutException
import java.security.MessageDigest
import java.security.SecureRandom
import kotlin.concurrent.thread

/** Shares this phone's screen with a viewer through the cloud room. */
class HostService : Service() {
    companion object {
        @Volatile var link = ""
        @Volatile var code = ""
    }
    @Volatile private var running = false
    @Volatile private var socket: Ws? = null
    private var projection: MediaProjection? = null
    private lateinit var reader: ImageReader

    override fun onBind(intent: Intent?): IBinder? = null

    private fun notice(text: String): Notification {
        getSystemService(NotificationManager::class.java).createNotificationChannel(NotificationChannel("share", "Screen sharing", NotificationManager.IMPORTANCE_LOW))
        val stop = PendingIntent.getService(this, 0, Intent(this, HostService::class.java).setAction("stop"), PendingIntent.FLAG_IMMUTABLE)
        return Notification.Builder(this, "share").setSmallIcon(android.R.drawable.ic_menu_share).setContentTitle("Tervia Connect").setContentText(text)
            .setOngoing(true).addAction(Notification.Action.Builder(null, "Stop sharing", stop).build()).build()
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent == null || intent.action == "stop") { stopSelf(); return START_NOT_STICKY }
        if (running) return START_NOT_STICKY
        if (Build.VERSION.SDK_INT >= 29) startForeground(1, notice("Waiting for a viewer"), ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PROJECTION)
        else startForeground(1, notice("Waiting for a viewer"))
        @Suppress("DEPRECATION") val data = intent.getParcelableExtra<Intent>("data") ?: return START_NOT_STICKY
        val cloud = intent.getStringExtra("cloud")!!.trimEnd('/')

        val screen = DisplayMetrics()
        @Suppress("DEPRECATION") getSystemService(WindowManager::class.java).defaultDisplay.getRealMetrics(screen)
        val scale = minOf(1f, 1280f / maxOf(screen.widthPixels, screen.heightPixels))
        val w = (screen.widthPixels * scale).toInt() and 1.inv()
        val h = (screen.heightPixels * scale).toInt() and 1.inv()
        reader = ImageReader.newInstance(w, h, PixelFormat.RGBA_8888, 2)
        projection = getSystemService(MediaProjectionManager::class.java).getMediaProjection(intent.getIntExtra("result", 0), data)?.also {
            it.registerCallback(object : MediaProjection.Callback() { override fun onStop() = stopSelf() }, Handler(Looper.getMainLooper()))
            it.createVirtualDisplay("tervia", w, h, screen.densityDpi, DisplayManager.VIRTUAL_DISPLAY_FLAG_AUTO_MIRROR, reader.surface, null, null)
        }

        val prefs = getSharedPreferences("host", MODE_PRIVATE)
        val key = prefs.getString("key", null) ?: ByteArray(32).also { SecureRandom().nextBytes(it) }.hex().also { prefs.edit().putString("key", it).apply() }
        val id = MessageDigest.getInstance("SHA-256").digest(key.toByteArray()).hex().take(32)
        link = "$cloud/#$id"
        code = "%08d".format(SecureRandom().nextInt(100_000_000))
        running = true
        thread {
            var failures = 0
            while (running && failures < 5) {
                try {
                    Ws("${cloud.replaceFirst("http", "ws")}/ws/host/$id?key=$key").use { ws ->
                        socket = ws
                        var first: String? = null
                        while (first == null) first = try { ws.readText() } catch (e: SocketTimeoutException) { ws.send(9, ByteArray(0)); null }
                        if (first == code) connect(ws, w, h, screen.widthPixels, screen.heightPixels)
                        else { failures++; ws.text("denied") }
                    }
                } catch (e: Exception) {
                    if (running) Thread.sleep(2000)
                }
            }
            if (running) stopSelf()
        }
        return START_NOT_STICKY
    }

    private fun connect(ws: Ws, w: Int, h: Int, realW: Int, realH: Int) {
        val offer = ws.readText()
        if (!offer.startsWith("o ")) return serve(ws, w, h, realW, realH)
        val peer = Peer(this, offer.substring(2))
        try {
            val answer = peer.answerSdp()
            if (answer == null) { ws.text("N"); return serve(ws, w, h, realW, realH) }
            ws.text("a $answer")
            serve(if (peer.awaitOpen()) peer else ws, w, h, realW, realH)
        } finally {
            peer.release()
        }
    }

    private var sound: AudioRecord? = null

    private fun capture(on: Boolean): Boolean {
        sound?.release(); sound = null
        val source = projection
        if (!on || source == null || Build.VERSION.SDK_INT < 29) return !on
        return try {
            val config = AudioPlaybackCaptureConfiguration.Builder(source).addMatchingUsage(AudioAttributes.USAGE_MEDIA).addMatchingUsage(AudioAttributes.USAGE_GAME).build()
            val format = AudioFormat.Builder().setEncoding(AudioFormat.ENCODING_PCM_16BIT).setSampleRate(44100).setChannelMask(AudioFormat.CHANNEL_IN_MONO).build()
            sound = AudioRecord.Builder().setAudioFormat(format).setBufferSizeInBytes(88200).setAudioPlaybackCaptureConfig(config).build().also { it.startRecording() }
            true
        } catch (e: Exception) { false }
    }

    private fun audioPacket(): ByteArray? {
        val record = sound ?: return null
        val buffer = ByteArray(44100)
        val n = record.read(buffer, 0, buffer.size, AudioRecord.READ_NON_BLOCKING)
        if (n <= 0) return null
        val out = ByteArrayOutputStream()
        DataOutputStream(out).apply { writeShort(44100); writeShort(1); writeShort(0xFFFE); writeShort(0) }
        out.write(buffer, 0, n)
        return out.toByteArray()
    }

    private fun serve(ws: Link, w: Int, h: Int, realW: Int, realH: Int) {
        val manager = getSystemService(NotificationManager::class.java)
        manager.notify(1, notice("A viewer is connected"))
        try {
            ws.text("M 1")
            var last: ByteArray? = null
            var sent = false
            var upload: java.io.OutputStream? = null
            while (running) {
                val (isText, bytes) = ws.read()
                if (!isText) { upload?.write(bytes); continue }
                val message = String(bytes, Charsets.UTF_8)
                when {
                    message == "au on" -> if (!capture(true)) ws.text("x Phone sound needs Android 10+ and the microphone permission")
                    message == "au off" -> capture(false)
                    message == "n" -> {
                        audioPacket()?.let { ws.send(2, it) }
                        val fresh = frame(w, h)
                        if (fresh != null) last = fresh
                        val out = if (fresh != null || !sent) last else null
                        if (out != null) { ws.send(2, out); sent = true } else { Thread.sleep(30); ws.text("=") }
                    }
                    message.startsWith("f ") -> { upload?.close(); upload = create(message.substring(2)); ws.text(if (upload == null) "x File not saved" else "x Receiving file") }
                    message == "fe" -> { upload?.close(); if (upload != null) ws.text("x File saved on the phone"); upload = null }
                    message.startsWith("c ") -> getSystemService(ClipboardManager::class.java).setPrimaryClip(ClipData.newPlainText("Tervia", message.substring(2)))
                    message == "g" -> ws.text("c " + getSharedPreferences("host", MODE_PRIVATE).getString("shared", "")!!)
                    message == "l" -> ws.text("L \n" + (java.io.File(filesDir, "share").list()?.joinToString("\n") ?: ""))
                    message.startsWith("r ") -> {
                        val file = java.io.File(java.io.File(filesDir, "share"), message.substring(2).substringAfterLast('/'))
                        if (file.isFile && file.length() <= 10_000_000) { ws.text("F ${file.name}"); ws.send(2, file.readBytes()) }
                        else ws.text("x File missing or over 10 MB")
                    }
                    else -> Touch.instance?.handle(message, realW, realH)
                }
            }
        } finally {
            capture(false)
            manager.notify(1, notice("Waiting for a viewer"))
        }
    }

    private fun create(name: String): java.io.OutputStream? {
        val clean = "tervia-" + name.substringAfterLast('/').substringAfterLast('\\').filter { it.isLetterOrDigit() || it in " ._-" }.take(100)
        return try {
            if (Build.VERSION.SDK_INT >= 29) {
                val values = ContentValues().apply { put(MediaStore.Downloads.DISPLAY_NAME, clean) }
                contentResolver.insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI, values)?.let { contentResolver.openOutputStream(it) }
            } else java.io.File(getExternalFilesDir(null), clean).outputStream()
        } catch (e: Exception) { null }
    }

    private fun frame(w: Int, h: Int): ByteArray? = reader.acquireLatestImage()?.use { image ->
        val plane = image.planes[0]
        val wide = Bitmap.createBitmap(plane.rowStride / plane.pixelStride, h, Bitmap.Config.ARGB_8888)
        wide.copyPixelsFromBuffer(plane.buffer)
        val out = ByteArrayOutputStream()
        DataOutputStream(out).apply { writeShort(w); writeShort(h); writeShort(0); writeShort(0) }
        Bitmap.createBitmap(wide, 0, 0, w, h).compress(Bitmap.CompressFormat.JPEG, 65, out)
        out.toByteArray()
    }

    private fun ByteArray.hex() = joinToString("") { "%02x".format(it) }

    override fun onDestroy() {
        running = false
        link = ""; code = ""
        socket?.close()
        projection?.stop()
        super.onDestroy()
    }
}

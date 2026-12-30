package com.aethryonlabs.tervia

import android.content.Context
import android.os.Handler
import android.os.Looper
import android.util.Base64
import android.webkit.JavascriptInterface
import android.webkit.WebView
import java.io.EOFException
import java.util.concurrent.CountDownLatch
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit

/** A connection to the viewer: the cloud WebSocket or a direct data channel. */
interface Link {
    fun read(): Pair<Boolean, ByteArray>
    fun send(opcode: Int, data: ByteArray)
    fun text(s: String) = send(1, s.toByteArray())
}

private const val PAGE = """<script>
const pc = new RTCPeerConnection({iceServers:[{urls:'stun:stun.cloudflare.com:3478'}]}); let ch, parts = [];
const enc = b => { let s = ''; for (let i = 0; i < b.length; i += 8192) s += String.fromCharCode(...b.subarray(i, i + 8192)); return btoa(s); };
const dec = s => Uint8Array.from(atob(s), c => c.charCodeAt(0));
pc.ondatachannel = e => { ch = e.channel; ch.binaryType = 'arraybuffer'; ch.onopen = () => T.open(); ch.onclose = () => T.closed();
  ch.onmessage = async m => { const b = new Uint8Array(m.data); parts.push(b.slice(1));
    if (b[0] & 1) { const whole = new Uint8Array(await new Blob(parts).arrayBuffer()); parts = []; T.message(!!(b[0] & 2), enc(whole)); } }; };
pc.onconnectionstatechange = () => { if (pc.connectionState === 'failed' || pc.connectionState === 'disconnected') T.closed(); };
async function answer(offer) {
  await pc.setRemoteDescription({type:'offer', sdp:new TextDecoder().decode(dec(offer))});
  await pc.setLocalDescription(await pc.createAnswer());
  await new Promise(done => { if (pc.iceGatheringState === 'complete') done(); pc.onicegatheringstatechange = () => pc.iceGatheringState === 'complete' && done(); setTimeout(done, 2500); });
  T.answer(pc.localDescription.sdp);
}
function send(kind, data) { const b = dec(data);
  for (let i = 0; i === 0 || i < b.length; i += 16000) { const p = b.subarray(i, i + 16000), c = new Uint8Array(p.length + 1); c[0] = kind | (i + 16000 >= b.length ? 1 : 0); c.set(p, 1); ch.send(c); } }
</script>"""

/** Direct WebRTC link through the system WebView, so the app needs no native library. */
class Peer(context: Context, offer: String) : Link {
    private val main = Handler(Looper.getMainLooper())
    private val inbox = LinkedBlockingQueue<Pair<Boolean, ByteArray>>()
    private val answered = CountDownLatch(1)
    private val opened = CountDownLatch(1)
    @Volatile private var sdp = ""
    @Volatile private var dead = false
    private var web: WebView? = null

    init {
        main.post {
            web = WebView(context).apply {
                settings.javaScriptEnabled = true
                addJavascriptInterface(this@Peer, "T")
                webViewClient = object : android.webkit.WebViewClient() {
                    override fun onPageFinished(view: WebView, url: String) {
                        view.evaluateJavascript("answer('${Base64.encodeToString(offer.toByteArray(), Base64.NO_WRAP)}')", null)
                    }
                }
                loadDataWithBaseURL("https://tervia.local/", PAGE, "text/html", "utf-8", null)
            }
        }
    }

    @JavascriptInterface fun answer(value: String) { sdp = value; answered.countDown() }
    @JavascriptInterface fun open() { opened.countDown() }
    @JavascriptInterface fun closed() { dead = true }
    @JavascriptInterface fun message(text: Boolean, data: String) { inbox.put(text to Base64.decode(data, Base64.NO_WRAP)) }

    fun answerSdp(): String? = if (answered.await(5, TimeUnit.SECONDS)) sdp else null
    fun awaitOpen() = opened.await(12, TimeUnit.SECONDS)

    override fun read(): Pair<Boolean, ByteArray> {
        if (dead) throw EOFException("closed")
        return inbox.poll(30, TimeUnit.SECONDS) ?: throw EOFException("timed out")
    }

    override fun send(opcode: Int, data: ByteArray) {
        val js = "send(${if (opcode == 1) 2 else 0},'${Base64.encodeToString(data, Base64.NO_WRAP)}')"
        main.post { web?.evaluateJavascript(js, null) }
    }

    fun release() { main.post { web?.destroy(); web = null } }
}

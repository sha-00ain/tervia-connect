package com.aethryonlabs.tervia

import java.io.*
import java.net.Socket
import java.net.URI
import java.security.SecureRandom
import java.util.Base64
import javax.net.ssl.SSLSocket
import javax.net.ssl.SSLSocketFactory

/** Small RFC 6455 client, enough for the Tervia protocol. */
class Ws(url: String) : Closeable, Link {
    private val random = SecureRandom()
    private val uri = URI(url)
    private val socket: Socket
    private val input: DataInputStream
    private val output: OutputStream

    init {
        val tls = uri.scheme == "wss"
        val port = if (uri.port > 0) uri.port else if (tls) 443 else 80
        socket = if (tls) (SSLSocketFactory.getDefault().createSocket(uri.host, port) as SSLSocket).apply {
            sslParameters = sslParameters.apply { endpointIdentificationAlgorithm = "HTTPS" }
        } else Socket(uri.host, port)
        socket.soTimeout = 30_000
        input = DataInputStream(BufferedInputStream(socket.getInputStream()))
        output = BufferedOutputStream(socket.getOutputStream())
        val key = Base64.getEncoder().encodeToString(ByteArray(16).also(random::nextBytes))
        val query = uri.rawQuery?.let { "?$it" } ?: ""
        output.write(("GET ${uri.rawPath}$query HTTP/1.1\r\nHost: ${uri.host}:$port\r\nUpgrade: websocket\r\n" +
            "Connection: Upgrade\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: $key\r\n\r\n").toByteArray())
        output.flush()
        val head = StringBuilder()
        while (!head.endsWith("\r\n\r\n")) {
            val b = input.read()
            if (b < 0 || head.length > 8192) throw IOException("bad handshake")
            head.append(b.toChar())
        }
        if (!head.startsWith("HTTP/1.1 101")) throw IOException(head.lineSequence().first())
    }

    @Synchronized
    override fun send(opcode: Int, data: ByteArray) {
        output.write(0x80 or opcode)
        when {
            data.size < 126 -> output.write(0x80 or data.size)
            data.size < 65536 -> { output.write(0xFE); output.write(data.size shr 8); output.write(data.size and 255) }
            else -> { output.write(0xFF); DataOutputStream(output).writeLong(data.size.toLong()) }
        }
        val mask = ByteArray(4).also(random::nextBytes)
        output.write(mask)
        output.write(ByteArray(data.size) { (data[it].toInt() xor mask[it % 4].toInt()).toByte() })
        output.flush()
    }


    /** Next message: true for text, false for binary, with its bytes. */
    override fun read(): Pair<Boolean, ByteArray> {
        val whole = ByteArrayOutputStream()
        var kind = 0
        while (true) {
            val first = input.readUnsignedByte()
            val second = input.readUnsignedByte()
            var size = (second and 127).toLong()
            if (size == 126L) size = input.readUnsignedShort().toLong() else if (size == 127L) size = input.readLong()
            if (size < 0 || size > 2_000_000) throw IOException("message too large")
            val data = ByteArray(size.toInt()).also { input.readFully(it) }
            when (val op = first and 15) {
                8 -> throw EOFException("closed")
                9 -> send(10, data)
                10 -> {}
                else -> {
                    if (op != 0) kind = op
                    whole.write(data)
                    if (whole.size() > 2_000_000) throw IOException("message too large")
                    if (first and 128 != 0) {
                        return (kind == 1) to whole.toByteArray()
                    }
                }
            }
        }
    }

    fun readText(): String {
        while (true) {
            val (text, data) = read()
            if (text) return String(data, Charsets.UTF_8)
        }
    }

    override fun close() = socket.close()
}

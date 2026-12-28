package pl.aridlin.codex;

import java.io.*;
import java.net.*;
import java.nio.*;
import java.nio.charset.StandardCharsets;
import java.security.*;
import java.security.cert.*;
import javax.net.ssl.*;
import org.json.JSONObject;

/** HTTPS to the relay, then a separate pinned TLS session to the laptop.
 * SSLEngine keeps the inner session on the outer streams even on Android
 * versions where an SSLSocket wrapper takes over the underlying socket FD.
 */
final class Tunnel implements Closeable {
    private static final String RELAY = "het.aridlin.pl";
    private static final int MAX = 12 * 1024 * 1024;
    private final Socket raw = new Socket();
    private SSLSocket relay;
    private SSLEngine peer;
    private InputStream in;
    private OutputStream out;
    private final ByteBuffer wireIn = empty(), wireOut = empty(), clear = empty();
    private static ByteBuffer empty() { return ByteBuffer.allocate(65536).limit(0); }

    void open(Pair pair) throws Exception {
        raw.connect(new InetSocketAddress(RELAY,443),8000);
        raw.setSoTimeout(12000);
        raw.setTcpNoDelay(true);
        relay = (SSLSocket)((SSLSocketFactory)SSLSocketFactory.getDefault()).createSocket(raw,RELAY,443,true);
        SSLParameters params = relay.getSSLParameters();
        params.setEndpointIdentificationAlgorithm("HTTPS");
        params.setApplicationProtocols(new String[]{"http/1.1"});
        relay.setSSLParameters(params);
        relay.startHandshake();
        in = relay.getInputStream();
        out = relay.getOutputStream();
        String request = "GET /codex-native/v1/connect HTTP/1.1\r\nHost: "+RELAY+
            "\r\nConnection: Upgrade\r\nUpgrade: codex-pair-v1\r\nX-Side: phone\r\nX-Channel: "+pair.channel+"\r\n\r\n";
        out.write(request.getBytes(StandardCharsets.US_ASCII));
        out.flush();
        StringBuilder head = new StringBuilder();
        while (head.length() < 8192) {
            int b = in.read();
            if (b < 0) throw new EOFException();
            head.append((char)b);
            if (head.length() >= 4 && head.substring(head.length()-4).equals("\r\n\r\n")) break;
        }
        String headers = head.toString().toLowerCase(java.util.Locale.ROOT);
        if (!headers.startsWith("http/1.1 101 ") || !headers.contains("\r\nupgrade: codex-pair-v1\r\n") ||
                !headers.endsWith("\r\n\r\n")) throw new IOException("Desktop unavailable");

        // A self-signed laptop identity, pinned out of band by the QR.
        X509TrustManager pinned = new X509TrustManager() {
            public X509Certificate[] getAcceptedIssuers() { return new X509Certificate[0]; }
            public void checkClientTrusted(X509Certificate[] chain,String auth) throws CertificateException {
                throw new CertificateException();
            }
            public void checkServerTrusted(X509Certificate[] chain,String auth) throws CertificateException {
                if (chain == null || chain.length != 1) throw new CertificateException();
                chain[0].checkValidity();
                try {
                    byte[] hash = MessageDigest.getInstance("SHA-256").digest(chain[0].getEncoded());
                    if (!Pair.hex(hash).equals(pair.pin)) throw new CertificateException("Laptop identity changed");
                } catch (NoSuchAlgorithmException e) { throw new CertificateException(e); }
            }
        };
        SSLContext ctx = SSLContext.getInstance("TLS");
        ctx.init(null,new TrustManager[]{pinned},null);
        peer = ctx.createSSLEngine("codex-native.invalid",443);
        peer.setUseClientMode(true);
        peer.setEnabledProtocols(new String[]{"TLSv1.3"});
        peer.beginHandshake();
        handshake();
    }

    private void handshake() throws IOException {
        for (;;) {
            switch (peer.getHandshakeStatus()) {
                case NEED_TASK:
                    Runnable task = peer.getDelegatedTask();
                    if (task == null) throw new SSLException("Missing task");
                    task.run();
                    break;
                case NEED_WRAP: wrap(ByteBuffer.allocate(0)); break;
                case NEED_UNWRAP: unwrap(); break;
                case FINISHED:
                case NOT_HANDSHAKING: return;
                default: throw new SSLException("Unsupported handshake");
            }
        }
    }

    private void wrap(ByteBuffer message) throws IOException {
        wireOut.clear();
        SSLEngineResult result = peer.wrap(message,wireOut);
        if (result.getStatus()!=SSLEngineResult.Status.OK) throw new SSLException("Cannot send");
        out.write(wireOut.array(),0,wireOut.position());
        out.flush();
    }

    private void unwrap() throws IOException {
        for (;;) {
            clear.compact();
            SSLEngineResult result = peer.unwrap(wireIn,clear);
            clear.flip();
            if (result.getStatus()==SSLEngineResult.Status.OK) return;
            if (result.getStatus()!=SSLEngineResult.Status.BUFFER_UNDERFLOW) throw new EOFException();
            wireIn.compact();
            if (!wireIn.hasRemaining()) throw new SSLException("Record too large");
            int n = in.read(wireIn.array(),wireIn.position(),wireIn.remaining());
            if (n <= 0) throw new EOFException();
            wireIn.position(wireIn.position()+n).flip();
        }
    }

    private byte[] receive(int size) throws IOException {
        if (size <= 0 || size > MAX) throw new IOException("Invalid response size");
        byte[] bytes = new byte[size];
        int pos = 0;
        while (pos < size) {
            handshake();
            if (!clear.hasRemaining()) { unwrap(); continue; }
            int n = Math.min(size-pos,clear.remaining());
            clear.get(bytes,pos,n);
            pos += n;
        }
        return bytes;
    }

    JSONObject exchange(JSONObject request) throws Exception {
        byte[] data = request.toString().getBytes(StandardCharsets.UTF_8);
        if (data.length > MAX) throw new IOException("Message too large");
        ByteBuffer frame = ByteBuffer.allocate(data.length+4).putInt(data.length).put(data).flip();
        while (frame.hasRemaining()) { handshake(); wrap(frame); }
        return new JSONObject(new String(receive(ByteBuffer.wrap(receive(4)).getInt()),StandardCharsets.UTF_8));
    }

    public void close() {
        try { raw.close(); } catch (IOException ignored) { }
    }
}

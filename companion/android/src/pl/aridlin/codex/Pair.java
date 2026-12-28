package pl.aridlin.codex;

import android.content.Context;
import android.security.keystore.KeyGenParameterSpec;
import android.security.keystore.KeyProperties;
import android.util.Base64;
import java.nio.charset.StandardCharsets;
import java.security.*;
import javax.crypto.*;
import javax.crypto.spec.GCMParameterSpec;
import org.json.JSONObject;

/** One laptop per installation. Never persist the disposable invitation. */
final class Pair {
    private static final String KEY = "codex.companion.v1";
    static final String PREFIX = "codexnative://pair/";
    final String channel, pin, token, invite;

    static String hex(byte[] data) {
        StringBuilder text = new StringBuilder();
        for (byte b : data) text.append(Character.forDigit((b & 255) >>> 4,16)).append(Character.forDigit(b & 15,16));
        return text.toString();
    }

    Pair(String link) {
        if (!link.matches("codexnative://pair/[0-9a-f]{64}/[0-9a-f]{64}/[0-9a-f]{64}"))
            throw new IllegalArgumentException();
        String[] parts = link.substring(PREFIX.length()).split("/");
        channel = parts[0];
        pin = parts[1];
        invite = parts[2];
        byte[] secret = new byte[32];
        new SecureRandom().nextBytes(secret);
        token = hex(secret);
    }

    private Pair(JSONObject saved) throws Exception {
        channel = saved.getString("channel");
        pin = saved.getString("pin");
        token = saved.getString("token");
        invite = "";
    }

    String code() throws Exception {
        byte[] digest = MessageDigest.getInstance("SHA-256").digest(token.getBytes(StandardCharsets.US_ASCII));
        int value = java.nio.ByteBuffer.wrap(digest).getInt() & 0x7fffffff;
        return String.format(java.util.Locale.ROOT,"%06d", value % 1000000);
    }

    private static KeyStore store() throws Exception {
        KeyStore keys = KeyStore.getInstance("AndroidKeyStore");
        keys.load(null);
        return keys;
    }

    static Key storageKey() throws Exception {
        Key key=store().getKey(KEY,null);
        if(key==null)throw new KeyStoreException("Pair the laptop first");
        return key;
    }

    void save(Context context) throws Exception {
        Key key = store().getKey(KEY, null);
        if (key == null) {
            KeyGenerator gen = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore");
            gen.init(new KeyGenParameterSpec.Builder(KEY, KeyProperties.PURPOSE_ENCRYPT | KeyProperties.PURPOSE_DECRYPT)
                .setBlockModes(KeyProperties.BLOCK_MODE_GCM).setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE).build());
            key = gen.generateKey();
        }
        Cipher cipher = Cipher.getInstance("AES/GCM/NoPadding");
        cipher.init(Cipher.ENCRYPT_MODE, key);
        JSONObject data = new JSONObject().put("channel",channel).put("pin",pin).put("token",token);
        byte[] encrypted = cipher.doFinal(data.toString().getBytes(StandardCharsets.UTF_8));
        if (!context.getSharedPreferences(KEY,0).edit().putString("iv",Base64.encodeToString(cipher.getIV(),2))
                .putString("pair",Base64.encodeToString(encrypted,2)).commit()) throw new java.io.IOException();
    }

    static Pair read(Context context) throws Exception {
        android.content.SharedPreferences prefs = context.getSharedPreferences(KEY,0);
        if (!prefs.contains("pair")) return null;
        Cipher cipher = Cipher.getInstance("AES/GCM/NoPadding");
        cipher.init(Cipher.DECRYPT_MODE,store().getKey(KEY,null),new GCMParameterSpec(128,Base64.decode(prefs.getString("iv",""),2)));
        byte[] data = cipher.doFinal(Base64.decode(prefs.getString("pair",""),2));
        return new Pair(new JSONObject(new String(data,StandardCharsets.UTF_8)));
    }

    static void forget(Context context) throws Exception {
        store().deleteEntry(KEY);
        if (!context.getSharedPreferences(KEY,0).edit().clear().commit()) throw new java.io.IOException();
    }
}

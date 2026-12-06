package im.weiyi.android;

import android.app.Activity;
import android.app.KeyguardManager;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.os.Build;
import android.security.keystore.KeyGenParameterSpec;
import android.security.keystore.KeyInfo;
import android.security.keystore.KeyProperties;
import android.util.Base64;

import org.json.JSONObject;

import java.io.File;
import java.security.KeyStore;
import java.security.SecureRandom;
import java.security.spec.KeySpec;
import java.util.Arrays;

import javax.crypto.Cipher;
import javax.crypto.KeyGenerator;
import javax.crypto.SecretKey;
import javax.crypto.SecretKeyFactory;
import javax.crypto.spec.GCMParameterSpec;

/** AndroidKeyStore wrapper used by the native SQLCipher session. */
public final class KeystoreBridge {
    public static final int AUTH_REQUEST = 0x4b31;
    private static final String ANDROID_KEYSTORE = "AndroidKeyStore";
    private static final String KEK_ALIAS = "im.weiyi.android.sqlcipher_kek.v1";
    private static final String WRAPPED_KEY_FILENAME = "weiyi_wrapped_sqlcipher_key.json";
    private static final int SQLCIPHER_KEY_BYTES = 32;
    private static final int GCM_TAG_BITS = 128;
    private static final String TRANSFORMATION = "AES/GCM/NoPadding";

    private final Activity activity;
    private final Context context;
    private final SecureRandom random = new SecureRandom();

    /* This remains private: the UI never receives a database key. */
    private native long nativeOpenCore(String path, byte[] key, String level);

    public static final class OpenedSession {
        public final long handle;
        public final String hardwareLevel;

        OpenedSession(long handle, String hardwareLevel) {
            this.handle = handle;
            this.hardwareLevel = hardwareLevel;
        }
    }

    public KeystoreBridge(Activity activity) {
        this.activity = activity;
        this.context = activity.getApplicationContext();
    }

    public boolean isDeviceSecure() {
        KeyguardManager km = (KeyguardManager) context.getSystemService(Context.KEYGUARD_SERVICE);
        return km != null && km.isDeviceSecure();
    }

    public String securityLevel() {
        if (!isDeviceSecure()) return "unavailable";
        try {
            KeyStore ks = KeyStore.getInstance(ANDROID_KEYSTORE);
            ks.load(null);
            SecretKey existing = (SecretKey) ks.getKey(KEK_ALIAS, null);
            return existing == null ? predictedLevel() : inspect(existing, false);
        } catch (Exception ignored) {
            return "software";
        }
    }

    public OpenedSession openDatabaseSession() throws Exception {
        if (!isDeviceSecure()) throw new SecurityException("device_lock_screen_not_set");
        System.loadLibrary("weiyi_ffi");

        File dir = new File(context.getNoBackupFilesDir(), "weiyi_data");
        if (!dir.isDirectory() && !dir.mkdirs()) throw new IllegalStateException("cannot_create_data_dir");

        File wrapped = new File(context.getNoBackupFilesDir(), WRAPPED_KEY_FILENAME);
        File db = new File(dir, "weiyi.db");
        boolean aliasExists = hasKeyAlias();
        // A previous database must never be made unreadable by silently generating a new KEK.
        // Only a genuinely empty install (no DB, wrapper, or alias) may create all three.
        if (db.exists()) {
            if (!wrapped.isFile() || !aliasExists) throw new SecurityException("protected_key_material_incomplete");
        } else if (wrapped.exists() || aliasExists) {
            // A crash may have persisted both pieces just before the first DB open; that is recoverable.
            if (!wrapped.isFile() || !aliasExists) throw new SecurityException("protected_key_material_incomplete");
        }
        KeyAndLevel master = getOrCreateMasterKey();
        byte[] raw = null;
        try {
            if (wrapped.isFile()) {
                raw = unwrap(master.key, wrapped);
            } else {
                raw = new byte[SQLCIPHER_KEY_BYTES];
                random.nextBytes(raw);
                wrapAndPersist(master.key, raw, master.level, wrapped);
            }
            long handle = nativeOpenCore(db.getAbsolutePath(), raw, master.level);
            if (handle == 0L) throw new IllegalStateException("native_core_open_failed");
            return new OpenedSession(handle, master.level);
        } finally {
            if (raw != null) Arrays.fill(raw, (byte) 0);
        }
    }

    public boolean beginAuthentication(String reason) {
        if (!isDeviceSecure()) return false;
        KeyguardManager km = (KeyguardManager) context.getSystemService(Context.KEYGUARD_SERVICE);
        if (km == null) return false;
        Intent intent = km.createConfirmDeviceCredentialIntent("OpenChat 身份验证", reason);
        if (intent == null) return false;
        activity.startActivityForResult(intent, AUTH_REQUEST);
        return true;
    }

    private static final class KeyAndLevel {
        final SecretKey key;
        final String level;

        KeyAndLevel(SecretKey key, String level) {
            this.key = key;
            this.level = level;
        }
    }

    private KeyAndLevel getOrCreateMasterKey() throws Exception {
        KeyStore ks = KeyStore.getInstance(ANDROID_KEYSTORE);
        ks.load(null);
        SecretKey existing = (SecretKey) ks.getKey(KEK_ALIAS, null);
        if (existing != null) return new KeyAndLevel(existing, inspect(existing, false));

        boolean hasStrongBox = Build.VERSION.SDK_INT >= 28
                && context.getPackageManager().hasSystemFeature(PackageManager.FEATURE_STRONGBOX_KEYSTORE);
        if (hasStrongBox) {
            try {
                SecretKey key = generate(true);
                return new KeyAndLevel(key, inspect(key, true));
            } catch (RuntimeException ignored) {
                // Fall through to the regular hardware-backed AndroidKeyStore.
            }
        }
        SecretKey key = generate(false);
        return new KeyAndLevel(key, inspect(key, false));
    }

    private boolean hasKeyAlias() throws Exception {
        KeyStore ks = KeyStore.getInstance(ANDROID_KEYSTORE);
        ks.load(null);
        return ks.containsAlias(KEK_ALIAS);
    }

    private SecretKey generate(boolean strongBox) throws Exception {
        KeyGenerator generator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, ANDROID_KEYSTORE);
        KeyGenParameterSpec.Builder builder = new KeyGenParameterSpec.Builder(
                KEK_ALIAS, KeyProperties.PURPOSE_ENCRYPT | KeyProperties.PURPOSE_DECRYPT)
                .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                .setKeySize(256)
                .setRandomizedEncryptionRequired(true);
        if (Build.VERSION.SDK_INT >= 28 && strongBox) builder.setIsStrongBoxBacked(true);
        generator.init(builder.build());
        return generator.generateKey();
    }

    private String inspect(SecretKey key, boolean requestedStrongBox) {
        try {
            SecretKeyFactory factory = SecretKeyFactory.getInstance(key.getAlgorithm(), ANDROID_KEYSTORE);
            KeySpec spec = factory.getKeySpec(key, KeyInfo.class);
            KeyInfo info = (KeyInfo) spec;
            if (Build.VERSION.SDK_INT >= 31) {
                switch (info.getSecurityLevel()) {
                    case KeyProperties.SECURITY_LEVEL_STRONGBOX: return "strong_box";
                    case KeyProperties.SECURITY_LEVEL_TRUSTED_ENVIRONMENT: return "tee";
                    default: return "software";
                }
            }
            @SuppressWarnings("deprecation") boolean inside = info.isInsideSecureHardware();
            return inside ? (requestedStrongBox ? "strong_box" : "tee") : "software";
        } catch (Exception ignored) {
            return "software";
        }
    }

    private String predictedLevel() {
        return Build.VERSION.SDK_INT >= 28
                && context.getPackageManager().hasSystemFeature(PackageManager.FEATURE_STRONGBOX_KEYSTORE)
                ? "strong_box" : "tee";
    }

    private void wrapAndPersist(SecretKey kek, byte[] raw, String level, File target) throws Exception {
        Cipher cipher = Cipher.getInstance(TRANSFORMATION);
        cipher.init(Cipher.ENCRYPT_MODE, kek);
        JSONObject json = new JSONObject();
        json.put("version", 1);
        json.put("key_alias", KEK_ALIAS);
        json.put("hardware_level", level);
        json.put("iv_b64", Base64.encodeToString(cipher.getIV(), Base64.NO_WRAP));
        json.put("ciphertext_b64", Base64.encodeToString(cipher.doFinal(raw), Base64.NO_WRAP));

        File parent = target.getParentFile();
        if (parent != null && !parent.isDirectory() && !parent.mkdirs()) throw new IllegalStateException("cannot_create_key_dir");
        File tmp = new File(parent, WRAPPED_KEY_FILENAME + ".tmp");
        java.io.FileOutputStream out = new java.io.FileOutputStream(tmp, false);
        try {
            out.write(json.toString().getBytes(java.nio.charset.StandardCharsets.UTF_8));
            out.getFD().sync();
        } finally {
            out.close();
        }
        if (!tmp.renameTo(target)) {
            java.io.FileOutputStream fallback = new java.io.FileOutputStream(target, false);
            try {
                fallback.write(json.toString().getBytes(java.nio.charset.StandardCharsets.UTF_8));
                fallback.getFD().sync();
            } finally {
                fallback.close();
            }
            // Do not leave a second wrapped-key copy behind.
            //noinspection ResultOfMethodCallIgnored
            tmp.delete();
        }
    }

    private byte[] unwrap(SecretKey kek, File source) throws Exception {
        JSONObject json = new JSONObject(readUtf8(source));
        byte[] iv = Base64.decode(json.getString("iv_b64"), Base64.NO_WRAP);
        byte[] ciphertext = Base64.decode(json.getString("ciphertext_b64"), Base64.NO_WRAP);
        try {
            Cipher cipher = Cipher.getInstance(TRANSFORMATION);
            cipher.init(Cipher.DECRYPT_MODE, kek, new GCMParameterSpec(GCM_TAG_BITS, iv));
            byte[] raw = cipher.doFinal(ciphertext);
            if (raw.length != SQLCIPHER_KEY_BYTES) {
                Arrays.fill(raw, (byte) 0);
                throw new SecurityException("invalid_sqlcipher_key_length");
            }
            return raw;
        } finally {
            Arrays.fill(iv, (byte) 0);
            Arrays.fill(ciphertext, (byte) 0);
        }
    }

    private static String readUtf8(File file) throws Exception {
        java.io.FileInputStream in = new java.io.FileInputStream(file);
        try {
            long n=file.length();
            if(n<=0 || n>16384)throw new SecurityException("invalid_key_wrapper");
            byte[] bytes = new byte[(int)n];
            new java.io.DataInputStream(in).readFully(bytes);
            return new String(bytes, java.nio.charset.StandardCharsets.UTF_8);
        } finally {
            in.close();
        }
    }
}

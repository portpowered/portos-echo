// Release CI only. Keep the existing Android signing key inside its keystore.
import java.io.InputStream;
import java.io.OutputStream;
import java.nio.file.Files;
import java.nio.file.Path;
import java.nio.file.StandardOpenOption;
import java.security.DigestInputStream;
import java.security.KeyStore;
import java.security.MessageDigest;
import java.security.PrivateKey;
import java.security.Signature;
import java.security.cert.Certificate;
import java.security.interfaces.RSAPublicKey;
import java.util.Collections;
import java.util.HexFormat;

final class SignEchoUpdate {
    private static final HexFormat HEX = HexFormat.of();

    public static void main(String[] args) throws Exception {
        var password = System.getenv("ECHO_SCREEN_KEYSTORE_PASSWORD").toCharArray();
        var store = KeyStore.getInstance(Path.of(System.getenv("ECHO_SCREEN_KEYSTORE")).toFile(), password);
        String name = signingAlias(store);
        Certificate cert = store.getCertificate(name);
        var fingerprint = HEX.formatHex(MessageDigest.getInstance("SHA-256").digest(cert.getEncoded()));
        if (!fingerprint.equals(System.getenv("ECHO_SCREEN_SIGNER_SHA256"))
                || !(cert.getPublicKey() instanceof RSAPublicKey rsa)
                || rsa.getModulus().bitLength() < 2048 || rsa.getModulus().bitLength() > 8192) {
            throw new IllegalArgumentException("Use the pinned release screen signer");
        }
        if (args.length == 1 && args[0].equals("public")) {
            System.out.write(cert.getPublicKey().getEncoded());
            System.out.flush();
            return;
        }
        if (args.length != 2 || !args[0].equals("sign")
                || !args[1].matches("(0|[1-9][0-9]{0,17})(\\.(0|[1-9][0-9]{0,17})){2}")) {
            throw new IllegalArgumentException("Expected public or sign MAJOR.MINOR.PATCH");
        }
        writeManifest(args[1], (PrivateKey) store.getKey(name, password), cert);
    }

    private static String signingAlias(KeyStore store) throws Exception {
        String found = null;
        for (String alias : Collections.list(store.aliases())) {
            if (store.isKeyEntry(alias)) {
                if (found != null) throw new IllegalArgumentException("Ambiguous signing key");
                found = alias;
            }
        }
        if (found == null) throw new IllegalArgumentException("Missing release signing key");
        return found;
    }

    private static void writeManifest(String version, PrivateKey key, Certificate cert) throws Exception {
        Path archive = Path.of("dist", "echo-" + version + "-armv7.tar.gz");
        var digest = MessageDigest.getInstance("SHA-256");
        long bytes;
        try (InputStream in = new DigestInputStream(Files.newInputStream(archive), digest)) {
            bytes = in.transferTo(OutputStream.nullOutputStream());
        }
        if (bytes < 1 || bytes > 256L * 1024 * 1024) throw new IllegalArgumentException("Invalid OTA size");
        String hash = HEX.formatHex(digest.digest());
        String body = "portos-echo-ota-v1\narmv7\n" + version + "\n" + bytes + "\n" + hash + "\n";
        byte[] input = body.getBytes(java.nio.charset.StandardCharsets.US_ASCII);
        var signer = Signature.getInstance("SHA256withRSA");
        signer.initSign(key);
        signer.update(input);
        byte[] signature = signer.sign();
        signer.initVerify(cert);
        signer.update(input);
        if (!signer.verify(signature)) throw new IllegalStateException("Release signature verification failed");
        String output = "{\"version\":\"%s\",\"bytes\":%d,\"sha256\":\"%s\",\"signature\":\"%s\"}\n"
                .formatted(version, bytes, hash, HEX.formatHex(signature));
        Files.writeString(Path.of("dist", "echo-update.json"), output, StandardOpenOption.CREATE_NEW);
    }
}

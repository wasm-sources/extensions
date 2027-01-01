import java.io.IOException;
import java.nio.file.Files;
import java.nio.file.LinkOption;
import java.nio.file.Path;
import java.nio.file.StandardOpenOption;
import java.nio.file.attribute.PosixFilePermissions;
import java.security.GeneralSecurityException;
import java.security.InvalidAlgorithmParameterException;
import java.security.KeyFactory;
import java.security.KeyPair;
import java.security.KeyPairGenerator;
import java.security.KeyPairGeneratorSpi;
import java.security.Provider;
import java.security.ProviderException;
import java.security.SecureRandom;
import java.security.Security;
import java.security.spec.AlgorithmParameterSpec;
import java.security.spec.ECGenParameterSpec;
import java.security.spec.PKCS8EncodedKeySpec;
import java.security.spec.X509EncodedKeySpec;
import java.util.List;
import java.util.Map;
import java.util.concurrent.atomic.AtomicInteger;

public final class CosmicReplay {
    private static final AtomicInteger sequence = new AtomicInteger();
    private static Path directory;
    private static boolean replay;

    public static void main(String[] args) throws Exception {
        Path tape = Path.of(System.getenv("HOST_HTTP_TAPE"));
        directory = tape.resolveSibling("keys");
        replay = switch (System.getenv("HOST_HTTP_TAPE_MODE")) {
            case "record" -> false;
            case "replay" -> true;
            default -> throw new IllegalArgumentException("Missing tape mode");
        };
        if (!tape.endsWith(".local-replay/cosmicscansid/id/tape")
                || !tape.toRealPath(LinkOption.NOFOLLOW_LINKS).equals(tape.toRealPath())) {
            throw new IOException("Unexpected CosmicScansID tape path");
        }
        if (!replay) {
            Files.createDirectory(directory, PosixFilePermissions.asFileAttribute(PosixFilePermissions.fromString("rwx------")));
        }
        if (!Files.isDirectory(directory, LinkOption.NOFOLLOW_LINKS)
                || !Files.getPosixFilePermissions(directory).equals(PosixFilePermissions.fromString("rwx------"))) {
            throw new IOException("Missing or insecure CosmicScansID local key directory");
        }
        if (replay) {
            for (String file : List.of("0.x509", "0.pk8", "1.x509", "1.pk8")) {
                Generator.checkFile(directory.resolve(file));
            }
        }
        if (Security.insertProviderAt(new LocalProvider(), 1) != 1) {
            throw new ProviderException("Cannot install local test provider");
        }
        suwayomi.tachidesk.host.MainKt.main(args);
    }

    private static final class LocalProvider extends Provider {
        private static final long serialVersionUID = 1L;

        LocalProvider() {
            super("CosmicRecorder", "1", "Local CosmicScansID recording");
            putService(new Service(this, "KeyPairGenerator", "EC", Generator.class.getName(), List.of(), Map.of()) {
                @Override public Object newInstance(Object parameter) {
                    return new Generator();
                }
            });
        }
    }

    public static final class Generator extends KeyPairGeneratorSpi {
        private final KeyPairGenerator delegate;
        private boolean session;

        public Generator() {
            try {
                delegate = KeyPairGenerator.getInstance("EC", "SunEC");
            } catch (GeneralSecurityException e) {
                throw new ProviderException(e);
            }
        }

        @Override public void initialize(int size, SecureRandom random) {
            session = false;
            delegate.initialize(size, random);
        }

        @Override public void initialize(AlgorithmParameterSpec spec, SecureRandom random)
                throws InvalidAlgorithmParameterException {
            delegate.initialize(spec, random);
            session = spec instanceof ECGenParameterSpec ec && ec.getName().equals("secp256r1")
                    && StackWalker.getInstance().walk(frames -> frames
                        .filter(frame -> !frame.getClassName().startsWith("java.security.")
                                && !frame.getClassName().equals(Generator.class.getName()))
                        .findFirst().map(frame -> frame.getClassName().equals("eu.kanade.tachiyomi.a.a.a.F")
                                && frame.getMethodName().equals("a")).orElse(false));
        }

        @Override public KeyPair generateKeyPair() {
            if (!session) return delegate.generateKeyPair();
            int index = sequence.getAndIncrement();
            Path pub = directory.resolve(index + ".x509");
            Path priv = directory.resolve(index + ".pk8");
            try {
                if (replay) {
                    KeyFactory factory = KeyFactory.getInstance("EC", "SunEC");
                    return new KeyPair(factory.generatePublic(new X509EncodedKeySpec(read(pub))),
                            factory.generatePrivate(new PKCS8EncodedKeySpec(read(priv))));
                }
                KeyPair pair = delegate.generateKeyPair();
                save(pub, pair.getPublic().getEncoded());
                save(priv, pair.getPrivate().getEncoded());
                return pair;
            } catch (IOException | GeneralSecurityException e) {
                throw new ProviderException("Cannot use local CosmicScansID session " + index, e);
            }
        }

        private static void save(Path path, byte[] encoded) throws IOException {
            Files.createFile(path, PosixFilePermissions.asFileAttribute(PosixFilePermissions.fromString("rw-------")));
            Files.write(path, encoded, StandardOpenOption.WRITE, LinkOption.NOFOLLOW_LINKS);
        }

        private static void checkFile(Path path) throws IOException {
            if (!Files.isRegularFile(path, LinkOption.NOFOLLOW_LINKS)
                    || !Files.getPosixFilePermissions(path).equals(PosixFilePermissions.fromString("rw-------"))) {
                throw new IOException("Missing or insecure local test key");
            }
        }

        private static byte[] read(Path path) throws IOException {
            checkFile(path);
            return Files.readAllBytes(path);
        }
    }
}

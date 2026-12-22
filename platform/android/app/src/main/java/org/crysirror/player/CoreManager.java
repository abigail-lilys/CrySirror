// SPDX-License-Identifier: MPL-2.0
package org.crysirror.player;

import android.app.AlertDialog;
import android.content.SharedPreferences;
import android.os.Handler;
import android.os.Looper;
import android.text.InputType;
import android.widget.Button;
import android.widget.EditText;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;
import android.widget.Toast;
import java.io.BufferedInputStream;
import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.net.HttpURLConnection;
import java.net.URL;
import java.nio.charset.StandardCharsets;
import java.security.MessageDigest;
import java.util.ArrayList;
import java.util.List;
import java.util.Locale;
import java.util.concurrent.ExecutorService;
import java.util.zip.ZipEntry;
import java.util.zip.ZipInputStream;
import org.json.JSONArray;
import org.json.JSONObject;

/**
 * On-demand dynamic core catalog, multi-mirror downloader (Range resume + SHA-256 + Zip Slip guard),
 * and mirror latency tester modeled after ShinkiEMU's modular core workflow.
 *
 * NOTE: Mirrors only accelerate raw byte transfer. Manifest URLs and SHA-256 digests should be
 * pinned/verified before admitting a dynamically loaded .so into production.
 */
final class CoreManager {
    private static final String DEFAULT_MANIFEST_URL =
        "https://github.com/" + MirrorConfig.DEFAULT_OWNER + "/" + MirrorConfig.DEFAULT_REPO
        + "/releases/latest/download/cores-manifest.json";
    private static final int CONNECT_TIMEOUT_MS = 8000;
    private static final int READ_TIMEOUT_MS = 20000;

    static final class CorePackage {
        final String id;
        final String name;
        final String engines;
        final String url;
        final String sha256;
        final String entryLibrary;
        final long sizeBytes;
        final String tag;
        final String file;

        CorePackage(String id, String name, String engines, String url, String sha256,
            String entryLibrary, long sizeBytes, String tag, String file) {
            this.id = id;
            this.name = name;
            this.engines = engines;
            this.url = url;
            this.sha256 = sha256;
            this.entryLibrary = entryLibrary;
            this.sizeBytes = sizeBytes;
            this.tag = tag;
            this.file = file;
        }
    }

    private CoreManager() {}

    static File coresRoot(MainActivity host) {
        return new File(host.getFilesDir(), "cores");
    }

    static File coreDir(MainActivity host, String id) {
        return new File(coresRoot(host), id);
    }

    static boolean isInstalled(MainActivity host, CorePackage pkg) {
        if (pkg.entryLibrary == null || pkg.entryLibrary.isEmpty()) return false;
        File lib = new File(coreDir(host, pkg.id), pkg.entryLibrary);
        return lib.isFile() && lib.length() > 0;
    }

    static void show(MainActivity host, ExecutorService io, Handler main) {
        SharedPreferences prefs = host.getPreferences(0);
        LinearLayout root = new LinearLayout(host);
        root.setOrientation(LinearLayout.VERTICAL);
        int pad = Math.round(20 * host.getResources().getDisplayMetrics().density);
        root.setPadding(pad, pad / 2, pad, pad / 2);

        TextView header = new TextView(host);
        header.setText("Active mirror: " + MirrorConfig.activeId(prefs)
            + "\nBundled engine: all-in-one (legacy build) · Core packs ready for split releases.");
        header.setTextSize(13);
        root.addView(header);

        Button testBtn = new Button(host);
        testBtn.setText("Test mirror latency");
        root.addView(testBtn);

        LinearLayout mirrorBox = new LinearLayout(host);
        mirrorBox.setOrientation(LinearLayout.VERTICAL);
        root.addView(mirrorBox);

        EditText customMirror = new EditText(host);
        customMirror.setHint("https://mirror.example.com/{url}");
        customMirror.setInputType(InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_URI);
        customMirror.setSingleLine(true);
        root.addView(customMirror);

        Button addMirrorBtn = new Button(host);
        addMirrorBtn.setText("Add custom mirror");
        root.addView(addMirrorBtn);

        TextView catalogStatus = new TextView(host);
        catalogStatus.setText("Core catalog: loading remote manifest…");
        catalogStatus.setPadding(0, pad / 2, 0, pad / 4);
        root.addView(catalogStatus);

        LinearLayout coreBox = new LinearLayout(host);
        coreBox.setOrientation(LinearLayout.VERTICAL);
        root.addView(coreBox);

        Runnable renderMirrors = () -> {
            mirrorBox.removeAllViews();
            String active = MirrorConfig.activeId(prefs);
            for (MirrorConfig.Mirror m : MirrorConfig.all(prefs)) {
                Button b = new Button(host);
                b.setAllCaps(false);
                b.setText((m.id.equals(active) ? "● " : "○ ") + m.label + " — " + m.template);
                b.setOnClickListener(v -> {
                    MirrorConfig.setActive(prefs, m.id);
                    header.setText("Active mirror: " + m.id
                        + "\nBundled engine: all-in-one · Core packs use SHA-256 verification.");
                    Toast.makeText(host, "Mirror switched to " + m.label, Toast.LENGTH_SHORT).show();
                });
                mirrorBox.addView(b);
            }
        };
        renderMirrors.run();

        addMirrorBtn.setOnClickListener(v -> {
            if (!MirrorConfig.addCustom(prefs, customMirror.getText().toString())) {
                Toast.makeText(host, "Enter a valid http(s) mirror URL prefix.", Toast.LENGTH_SHORT).show();
                return;
            }
            customMirror.setText("");
            renderMirrors.run();
            header.setText("Active mirror: " + MirrorConfig.activeId(prefs));
            Toast.makeText(host, "Custom mirror added and activated.", Toast.LENGTH_SHORT).show();
        });

        testBtn.setOnClickListener(v -> {
            testBtn.setEnabled(false);
            testBtn.setText("Testing mirrors…");
            io.execute(() -> {
                StringBuilder report = new StringBuilder();
                for (MirrorConfig.Mirror m : MirrorConfig.ordered(prefs)) {
                    String probeUrl = MirrorConfig.expand(m.template, DEFAULT_MANIFEST_URL,
                        MirrorConfig.DEFAULT_OWNER, MirrorConfig.DEFAULT_REPO, "latest", "cores-manifest.json");
                    long start = System.currentTimeMillis();
                    String result;
                    HttpURLConnection conn = null;
                    try {
                        conn = (HttpURLConnection) new URL(probeUrl).openConnection();
                        conn.setRequestMethod("HEAD");
                        conn.setConnectTimeout(CONNECT_TIMEOUT_MS);
                        conn.setReadTimeout(CONNECT_TIMEOUT_MS);
                        conn.setInstanceFollowRedirects(true);
                        int code = conn.getResponseCode();
                        long ms = System.currentTimeMillis() - start;
                        result = "HTTP " + code + " · " + ms + " ms";
                    } catch (Exception e) {
                        result = "unreachable (" + e.getClass().getSimpleName() + ")";
                    } finally {
                        if (conn != null) conn.disconnect();
                    }
                    report.append(m.id).append(": ").append(result).append("\n");
                }
                String finalReport = report.toString().trim();
                main.post(() -> {
                    testBtn.setEnabled(true);
                    testBtn.setText("Test mirror latency");
                    catalogStatus.setText(finalReport);
                });
            });
        });

        // Fetch manifest from ordered mirrors asynchronously.
        io.execute(() -> {
            List<CorePackage> loaded = null;
            String manifestSource = null;
            for (MirrorConfig.Mirror m : MirrorConfig.ordered(prefs)) {
                String url = MirrorConfig.expand(m.template, DEFAULT_MANIFEST_URL,
                    MirrorConfig.DEFAULT_OWNER, MirrorConfig.DEFAULT_REPO, "latest", "cores-manifest.json");
                try {
                    String body = fetchString(url);
                    loaded = parseManifest(body);
                    manifestSource = m.id;
                    break;
                } catch (Exception ignored) { }
            }
            final List<CorePackage> packages = loaded;
            final String source = manifestSource;
            main.post(() -> {
                coreBox.removeAllViews();
                if (packages == null || packages.isEmpty()) {
                    catalogStatus.setText("No remote cores-manifest.json found yet. Publish a core release or switch mirror.");
                    TextView tip = new TextView(host);
                    tip.setText("Expected asset: cores-manifest.json on GitHub Releases\n"
                        + "Schema example: platform/android/cores-manifest.example.json");
                    tip.setTextSize(12);
                    coreBox.addView(tip);
                    return;
                }
                catalogStatus.setText("Loaded " + packages.size() + " core pack(s) via " + source + ":");
                for (CorePackage pkg : packages) {
                    boolean installed = isInstalled(host, pkg);
                    Button b = new Button(host);
                    b.setAllCaps(false);
                    String sizeLabel = pkg.sizeBytes > 0
                        ? String.format(Locale.US, "%.1f MB", pkg.sizeBytes / (1024.0 * 1024.0))
                        : "size n/a";
                    b.setText((installed ? "[Installed] " : "[Download] ")
                        + pkg.name + " (" + sizeLabel + ")\n" + pkg.engines);
                    b.setOnClickListener(v -> {
                        if (installed) {
                            deleteRecursive(coreDir(host, pkg.id));
                            Toast.makeText(host, "Removed " + pkg.name, Toast.LENGTH_SHORT).show();
                            b.setText("[Download] " + pkg.name + " (" + sizeLabel + ")\n" + pkg.engines);
                            return;
                        }
                        b.setEnabled(false);
                        b.setText("Downloading " + pkg.name + "…");
                        io.execute(() -> {
                            String outcome;
                            try {
                                installPackage(host, prefs, pkg);
                                outcome = null;
                            } catch (Exception e) {
                                outcome = e.getMessage();
                            }
                            final String err = outcome;
                            main.post(() -> {
                                b.setEnabled(true);
                                if (err == null) {
                                    b.setText("[Installed] " + pkg.name + " (" + sizeLabel + ")\n" + pkg.engines);
                                    Toast.makeText(host, "Installed " + pkg.name + " (SHA-256 verified)", Toast.LENGTH_SHORT).show();
                                } else {
                                    b.setText("[Retry] " + pkg.name + " (" + sizeLabel + ")\n" + pkg.engines);
                                    Toast.makeText(host, "Install failed: " + err, Toast.LENGTH_LONG).show();
                                }
                            });
                        });
                    });
                    coreBox.addView(b);
                }
            });
        });

        ScrollView scroll = new ScrollView(host);
        scroll.addView(root);
        new AlertDialog.Builder(host)
            .setTitle("Cores & Mirrors")
            .setView(scroll)
            .setPositiveButton("Close", null)
            .show();
    }

    static List<CorePackage> parseManifest(String json) throws Exception {
        JSONObject obj = new JSONObject(json);
        JSONArray arr = obj.getJSONArray("cores");
        List<CorePackage> out = new ArrayList<>();
        for (int i = 0; i < arr.length(); i++) {
            JSONObject item = arr.getJSONObject(i);
            if (!"arm64-v8a".equals(item.optString("abi", "arm64-v8a"))) continue;
            String id = item.getString("id");
            if (!id.matches("[a-z0-9][a-z0-9._-]{0,63}")) throw new IOException("Invalid core id: " + id);
            out.add(new CorePackage(
                id,
                item.optString("name", id),
                item.optString("engines", ""),
                item.getString("url"),
                item.getString("sha256").toLowerCase(Locale.US),
                item.getString("entry_library"),
                item.optLong("size_bytes", 0),
                item.optString("tag", ""),
                item.optString("file", "")
            ));
        }
        return out;
    }

    private static String fetchString(String urlString) throws IOException {
        HttpURLConnection conn = (HttpURLConnection) new URL(urlString).openConnection();
        conn.setConnectTimeout(CONNECT_TIMEOUT_MS);
        conn.setReadTimeout(READ_TIMEOUT_MS);
        conn.setInstanceFollowRedirects(true);
        try {
            int code = conn.getResponseCode();
            if (code < 200 || code >= 300) throw new IOException("HTTP " + code);
            try (InputStream in = conn.getInputStream()) {
                java.io.ByteArrayOutputStream buf = new java.io.ByteArrayOutputStream();
                byte[] chunk = new byte[8192];
                int n;
                int total = 0;
                while ((n = in.read(chunk)) != -1) {
                    total += n;
                    if (total > 2 * 1024 * 1024) throw new IOException("Manifest too large");
                    buf.write(chunk, 0, n);
                }
                return buf.toString(StandardCharsets.UTF_8.name());
            }
        } finally {
            conn.disconnect();
        }
    }

    private static void installPackage(MainActivity host, SharedPreferences prefs, CorePackage pkg) throws Exception {
        if (pkg.sha256.length() != 64) throw new IOException("Missing valid SHA-256 digest");
        File cacheDir = new File(host.getCacheDir(), "core-downloads");
        if (!cacheDir.isDirectory() && !cacheDir.mkdirs()) throw new IOException("Create download cache");
        File part = new File(cacheDir, pkg.id + ".zip.part");
        Exception lastError = null;
        for (MirrorConfig.Mirror m : MirrorConfig.ordered(prefs)) {
            String downloadUrl = MirrorConfig.expand(m.template, pkg.url,
                MirrorConfig.DEFAULT_OWNER, MirrorConfig.DEFAULT_REPO, pkg.tag, pkg.file);
            try {
                downloadWithResume(downloadUrl, part);
                String actual = sha256(part);
                if (!actual.equals(pkg.sha256)) {
                    part.delete();
                    throw new IOException("SHA-256 mismatch via " + m.id);
                }
                unpackAtomically(host, pkg, part);
                part.delete();
                return;
            } catch (Exception e) {
                lastError = e;
            }
        }
        throw lastError == null ? new IOException("All mirrors failed") : lastError;
    }

    private static void downloadWithResume(String urlString, File target) throws IOException {
        long existing = target.isFile() ? target.length() : 0;
        HttpURLConnection conn = (HttpURLConnection) new URL(urlString).openConnection();
        conn.setConnectTimeout(CONNECT_TIMEOUT_MS);
        conn.setReadTimeout(READ_TIMEOUT_MS);
        conn.setInstanceFollowRedirects(true);
        if (existing > 0) conn.setRequestProperty("Range", "bytes=" + existing + "-");
        try {
            int code = conn.getResponseCode();
            boolean append = (code == HttpURLConnection.HTTP_PARTIAL);
            if (code == 416) return; // Already complete
            if (code != HttpURLConnection.HTTP_OK && !append) throw new IOException("HTTP " + code);
            try (InputStream in = new BufferedInputStream(conn.getInputStream());
                 OutputStream out = new FileOutputStream(target, append)) {
                byte[] buf = new byte[65536];
                int n;
                while ((n = in.read(buf)) != -1) out.write(buf, 0, n);
            }
        } finally {
            conn.disconnect();
        }
    }

    private static String sha256(File file) throws Exception {
        MessageDigest digest = MessageDigest.getInstance("SHA-256");
        try (InputStream in = new FileInputStream(file)) {
            byte[] buf = new byte[65536];
            int n;
            while ((n = in.read(buf)) != -1) digest.update(buf, 0, n);
        }
        StringBuilder hex = new StringBuilder(64);
        for (byte b : digest.digest()) hex.append(String.format(Locale.US, "%02x", b));
        return hex.toString();
    }

    private static void unpackAtomically(MainActivity host, CorePackage pkg, File zipFile) throws IOException {
        File stagingRoot = new File(coresRoot(host), ".staging");
        File staging = new File(stagingRoot, pkg.id);
        deleteRecursive(staging);
        if (!staging.mkdirs()) throw new IOException("Create staging directory");
        String canonicalBase = staging.getCanonicalPath() + File.separator;
        try (ZipInputStream zis = new ZipInputStream(new BufferedInputStream(new FileInputStream(zipFile)))) {
            ZipEntry entry;
            while ((entry = zis.getNextEntry()) != null) {
                File outFile = new File(staging, entry.getName());
                if (!outFile.getCanonicalPath().startsWith(canonicalBase)) {
                    throw new IOException("Unsafe zip entry: " + entry.getName());
                }
                if (entry.isDirectory()) {
                    if (!outFile.isDirectory() && !outFile.mkdirs()) throw new IOException("Create dir failed");
                } else {
                    File parent = outFile.getParentFile();
                    if (parent != null && !parent.isDirectory() && !parent.mkdirs()) throw new IOException("Create parent failed");
                    try (OutputStream out = new FileOutputStream(outFile)) {
                        byte[] buf = new byte[65536];
                        int n;
                        while ((n = zis.read(buf)) != -1) out.write(buf, 0, n);
                    }
                }
                zis.closeEntry();
            }
        }
        File entryLib = new File(staging, pkg.entryLibrary);
        if (!entryLib.isFile() || entryLib.length() == 0) {
            deleteRecursive(staging);
            throw new IOException("Missing entry library: " + pkg.entryLibrary);
        }
        File dest = coreDir(host, pkg.id);
        deleteRecursive(dest);
        if (!dest.getParentFile().isDirectory() && !dest.getParentFile().mkdirs()) {
            throw new IOException("Create cores root");
        }
        if (!staging.renameTo(dest)) throw new IOException("Activate core package");
    }

    private static void deleteRecursive(File file) {
        if (file == null || !file.exists()) return;
        File[] children = file.listFiles();
        if (children != null) for (File child : children) deleteRecursive(child);
        file.delete();
    }
}

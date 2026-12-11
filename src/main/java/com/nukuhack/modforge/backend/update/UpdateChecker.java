package com.nukuhack.modforge.backend.update;

import java.io.IOException;
import java.io.Reader;
import java.io.Writer;
import java.net.URI;
import java.net.http.HttpClient;
import java.net.http.HttpRequest;
import java.net.http.HttpResponse;
import java.nio.charset.StandardCharsets;
import java.nio.file.*;
import java.time.Duration;
import java.util.Optional;
import java.util.Properties;
import java.util.function.Consumer;
import java.util.regex.Pattern;

/**
 * Asks GitHub for the latest release and tells the user once per new version. Never blocks startup, never throws:
 * any network or parsing problem simply means "no update known". Can be switched off with
 * {@code enabled=false} in {@code update-check.properties} or {@code -Dmodforge.noupdatecheck=true}.
 */
public final class UpdateChecker {
	
	public record Release(String tag, String url) {}
	
	@FunctionalInterface
	public interface Fetcher { String fetch() throws IOException; }
	
	private static final Pattern TAG = Pattern.compile("\"tag_name\"\\s*:\\s*\"([^\"]+)\"");
	private static final Pattern URL = Pattern.compile("\"html_url\"\\s*:\\s*\"([^\"]+)\"");
	
	private UpdateChecker() {}
	
	public static Fetcher githubFetcher(String repo) {
		var client = HttpClient.newBuilder().connectTimeout(Duration.ofSeconds(5)).followRedirects(HttpClient.Redirect.NORMAL).build();
		return () -> {
			try {
				var req = HttpRequest.newBuilder(URI.create("https://api.github.com/repos/" + repo + "/releases/latest"))
						.timeout(Duration.ofSeconds(5)).header("Accept", "application/vnd.github+json").header("User-Agent", "ModForge").GET().build();
				var res = client.send(req, HttpResponse.BodyHandlers.ofString(StandardCharsets.UTF_8));
				if (res.statusCode() != 200) throw new IOException("HTTP " + res.statusCode());
				return res.body();
			} catch (InterruptedException e) {
				Thread.currentThread().interrupt();
				throw new IOException(e);
			}
		};
	}
	
	static Optional<Release> parseLatest(String json) {
		var t = TAG.matcher(json);
		if (! t.find()) return Optional.empty();
		var u = URL.matcher(json);
		String url = u.find() ? u.group(1).replace("\\/", "/") : "https://github.com/" + AppInfo.REPO + "/releases/latest";
		return Optional.of(new Release(t.group(1), url));
	}
	
	/** Leading numeric dotted part ("v0.5.12-rc1" → [0,5,12]); null if there is none ("dev"). */
	static int[] parseVersion(String v) {
		if (v == null) return null;
		var m = Pattern.compile("^v?(\\d+(?:\\.\\d+){0,3})").matcher(v.trim());
		if (! m.find()) return null;
		String[] p = m.group(1).split("\\.");
		int[] out = new int[p.length];
		try {
			for (int i = 0; i < p.length; i++) out[i] = Integer.parseInt(p[i]);
		} catch (NumberFormatException e) { return null; }
		return out;
	}
	
	public static boolean isNewer(String current, String latest) {
		int[] a = parseVersion(current), b = parseVersion(latest);
		if (a == null || b == null) return false; // dev builds never nag
		for (int i = 0; i < Math.max(a.length, b.length); i++) {
			int x = i < a.length ? a[i] : 0, y = i < b.length ? b[i] : 0;
			if (x != y) return y > x;
		}
		return false;
	}
	
	/** @return the latest release if it is newer than {@code current} */
	public static Optional<Release> check(String current, Fetcher fetcher) {
		try {
			return parseLatest(fetcher.fetch()).filter(r -> isNewer(current, r.tag()));
		} catch (IOException | RuntimeException e) {
			return Optional.empty();
		}
	}
	
	// ── once-per-version bookkeeping ───────────────────────────────────────
	
	public static final class State {
		public boolean enabled = true;
		public String lastNotified = "";
		
		public static State load(Path file) {
			var s = new State();
			if (! Files.isRegularFile(file)) return s;
			var p = new Properties();
			try (Reader r = Files.newBufferedReader(file, StandardCharsets.UTF_8)) { p.load(r); }
			catch (IOException | IllegalArgumentException e) { return s; }
			s.enabled = Boolean.parseBoolean(p.getProperty("enabled", "true"));
			s.lastNotified = p.getProperty("lastNotified", "");
			return s;
		}
		
		public void save(Path file) throws IOException {
			var p = new Properties();
			p.setProperty("enabled", Boolean.toString(enabled));
			p.setProperty("lastNotified", lastNotified);
			if (file.getParent() != null) Files.createDirectories(file.getParent());
			try (Writer w = Files.newBufferedWriter(file, StandardCharsets.UTF_8)) { p.store(w, "ModForge update check (set enabled=false to turn it off)"); }
		}
	}
	
	/**
	 * Background check (daemon thread). {@code onUpdate} is called at most once per new version.
	 */
	public static void checkInBackground(Path stateFile, String current, Fetcher fetcher, Consumer<Release> onUpdate) {
		if (Boolean.getBoolean("modforge.noupdatecheck")) return;
		var t = new Thread(() -> {
			var state = State.load(stateFile);
			if (! state.enabled) return;
			check(current, fetcher).ifPresent(r -> {
				if (r.tag().equals(state.lastNotified)) return;
				state.lastNotified = r.tag();
				try { state.save(stateFile); } catch (IOException ignored) { /* worst case: asked again next start */ }
				onUpdate.accept(r);
			});
		}, "update-check");
		t.setDaemon(true);
		t.start();
	}
}

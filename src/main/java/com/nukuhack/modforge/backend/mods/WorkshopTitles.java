package com.nukuhack.modforge.backend.mods;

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
import java.util.regex.Pattern;

/**
 * Steam Workshop item titles ({@code steamcommunity.com/sharedfiles/filedetails/?id=…}), cached on disk so the
 * network is hit once per item. Every failure just means "no title" – scanning never depends on it.
 */
public final class WorkshopTitles {
	private static final Pattern TITLE = Pattern.compile("<title>\\s*Steam Workshop::(.*?)</title>", Pattern.CASE_INSENSITIVE | Pattern.DOTALL);
	
	@FunctionalInterface
	public interface Fetcher { String fetch(String workshopId) throws IOException; }
	
	private final Path cacheFile;
	private final Fetcher fetcher;
	private final Properties cache = new Properties();
	private boolean dirty;
	
	public WorkshopTitles(Path cacheFile, Fetcher fetcher) {
		this.cacheFile = cacheFile;
		this.fetcher = fetcher;
		if (cacheFile != null && Files.isRegularFile(cacheFile)) {
			try (Reader r = Files.newBufferedReader(cacheFile, StandardCharsets.UTF_8)) { cache.load(r); }
			catch (IOException | IllegalArgumentException ignored) { cache.clear(); }
		}
	}
	
	/** Real network fetcher (5 s timeouts). */
	public static Fetcher http() {
		var client = HttpClient.newBuilder().connectTimeout(Duration.ofSeconds(5)).followRedirects(HttpClient.Redirect.NORMAL).build();
		return id -> {
			try {
				var req = HttpRequest.newBuilder(URI.create("https://steamcommunity.com/sharedfiles/filedetails/?id=" + id))
						.timeout(Duration.ofSeconds(5)).header("User-Agent", "ModForge").GET().build();
				var res = client.send(req, HttpResponse.BodyHandlers.ofString(StandardCharsets.UTF_8));
				if (res.statusCode() != 200) throw new IOException("HTTP " + res.statusCode());
				return res.body();
			} catch (InterruptedException e) {
				Thread.currentThread().interrupt();
				throw new IOException(e);
			}
		};
	}
	
	static Optional<String> parseTitle(String html) {
		var m = TITLE.matcher(html);
		if (! m.find()) return Optional.empty();
		String t = m.group(1).replace("&amp;", "&").replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&#39;", "'").trim();
		return t.isEmpty() ? Optional.empty() : Optional.of(t);
	}
	
	/** Cached title, or fetched (when a fetcher is set) and cached. Only numeric ids are ever requested. */
	public synchronized Optional<String> title(String workshopId) {
		if (! workshopId.matches("\\d{1,20}")) return Optional.empty();
		String hit = cache.getProperty(workshopId);
		if (hit != null) return Optional.of(hit);
		if (fetcher == null) return Optional.empty();
		try {
			var t = parseTitle(fetcher.fetch(workshopId));
			t.ifPresent(v -> { cache.setProperty(workshopId, v); dirty = true; });
			return t;
		} catch (IOException | RuntimeException e) {
			return Optional.empty();
		}
	}
	
	public synchronized void flush() {
		if (! dirty || cacheFile == null) return;
		try {
			if (cacheFile.getParent() != null) Files.createDirectories(cacheFile.getParent());
			try (Writer w = Files.newBufferedWriter(cacheFile, StandardCharsets.UTF_8)) { cache.store(w, "Workshop titles"); }
			dirty = false;
		} catch (IOException ignored) {}
	}
	
	/** Manifest name → cached/online Workshop title → folder fallback. */
	public ConflictScanner.NameResolver resolver() {
		return (dir, source, folder) -> {
			String n = ConflictScanner.manifestName(dir);
			if (n != null) return n;
			if (source == ConflictScanner.Source.WORKSHOP) {
				var t = title(folder);
				if (t.isPresent()) return t.get();
			}
			return ConflictScanner.fallbackName(source, folder);
		};
	}
}

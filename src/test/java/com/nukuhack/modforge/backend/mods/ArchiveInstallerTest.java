package com.nukuhack.modforge.backend.mods;

import org.junit.jupiter.api.Test;

import java.io.*;
import java.nio.charset.StandardCharsets;
import java.nio.file.*;
import java.util.*;
import java.util.zip.*;

import static org.junit.jupiter.api.Assertions.*;

class ArchiveInstallerTest {
	
	private static final String MANIFEST = "<?xml version=\"1.0\"?><kcd_mod><info><name>X</name><modid>%s</modid></info></kcd_mod>";
	
	private static Path tmp() throws IOException { return Files.createTempDirectory("mf-arch"); }
	
	private static Path zip(Path dir, String name, Map<String, String> files) throws IOException {
		Path z = dir.resolve(name);
		try (var out = new ZipOutputStream(Files.newOutputStream(z))) {
			for (var e : files.entrySet()) {
				out.putNextEntry(new ZipEntry(e.getKey()));
				out.write(e.getValue().getBytes(StandardCharsets.UTF_8));
				out.closeEntry();
			}
		}
		return z;
	}
	
	@Test
	void zipWithWrapperFolderInstallsModFolder() throws Exception {
		var d = tmp();
		var z = zip(d, "cool.zip", new LinkedHashMap<>(Map.of(
				"Cool/mod.manifest", MANIFEST.formatted("cool"),
				"Cool/Data/a.pak", "PAK")));
		var mods = d.resolve("Mods");
		assertEquals(List.of("Cool"), ArchiveInstaller.install(z, mods));
		assertTrue(Files.isRegularFile(mods.resolve("Cool/mod.manifest")));
		assertEquals("PAK", Files.readString(mods.resolve("Cool/Data/a.pak")));
		try (var s = Files.list(mods)) { assertEquals(1, s.count(), "staging folder must be cleaned up"); }
	}
	
	@Test
	void manifestAtArchiveRootUsesModIdAsFolder() throws Exception {
		var d = tmp();
		var z = zip(d, "download (1).zip", new LinkedHashMap<>(Map.of(
				"mod.manifest", MANIFEST.formatted("my_mod_id"), "Localization/x.pak", "L")));
		assertEquals(List.of("my_mod_id"), ArchiveInstaller.install(z, d.resolve("Mods")));
		assertTrue(Files.isRegularFile(d.resolve("Mods/my_mod_id/Localization/x.pak")));
	}
	
	@Test
	void archiveWithoutManifestIsRejectedAndLeavesNothingBehind() throws Exception {
		var d = tmp();
		var z = zip(d, "junk.zip", Map.of("readme.txt", "hi"));
		var mods = d.resolve("Mods");
		assertThrows(IOException.class, () -> ArchiveInstaller.install(z, mods));
		try (var s = Files.list(mods)) { assertEquals(0, s.count()); }
	}
	
	@Test
	void zipSlipIsBlocked() throws Exception {
		var d = tmp();
		var z = zip(d, "evil.zip", new LinkedHashMap<>(Map.of(
				"ok/mod.manifest", MANIFEST.formatted("e"), "../../evil.txt", "x")));
		var e = assertThrows(IOException.class, () -> ArchiveInstaller.install(z, d.resolve("deep/Mods")));
		assertTrue(e.getMessage().contains("unsafe"));
		assertFalse(Files.exists(d.resolve("evil.txt")));
		assertFalse(Files.exists(d.resolve("deep/evil.txt")));
	}
	
	@Test
	void garbageAndTruncatedArchivesFailCleanly() throws Exception {
		var d = tmp();
		var g = d.resolve("a.zip"); Files.writeString(g, "this is not an archive at all");
		assertThrows(IOException.class, () -> ArchiveInstaller.install(g, d.resolve("Mods")));
		var good = zip(d, "g.zip", Map.of("m/mod.manifest", MANIFEST.formatted("m")));
		byte[] b = Files.readAllBytes(good);
		var cut = d.resolve("cut.zip"); Files.write(cut, Arrays.copyOf(b, b.length / 2));
		assertThrows(IOException.class, () -> ArchiveInstaller.install(cut, d.resolve("Mods2")));
	}
	
	@Test
	void reinstallOverwritesFiles() throws Exception {
		var d = tmp(); var mods = d.resolve("Mods");
		ArchiveInstaller.install(zip(d, "v1.zip", new LinkedHashMap<>(Map.of("M/mod.manifest", MANIFEST.formatted("m"), "M/f.txt", "old"))), mods);
		ArchiveInstaller.install(zip(d, "v2.zip", new LinkedHashMap<>(Map.of("M/mod.manifest", MANIFEST.formatted("m"), "M/f.txt", "new"))), mods);
		assertEquals("new", Files.readString(mods.resolve("M/f.txt")));
	}
	
	/** Interop with the real thing: GNU tar (long names, nested dirs) – skipped silently where `tar` is absent. */
	@Test
	void tarAndTarGzProducedByRealTarAreReadCorrectly() throws Exception {
		var d = tmp();
		var src = d.resolve("src/LongModName");
		String longDir = "very_long_directory_name_".repeat(6);
		Files.createDirectories(src.resolve(longDir));
		Files.writeString(src.resolve("mod.manifest"), MANIFEST.formatted("long"));
		Files.writeString(src.resolve(longDir).resolve("file_with_a_long_name_" + "x".repeat(60) + ".txt"), "payload");
		for (String[] spec : new String[][]{{"t.tar", "-cf"}, {"t.tar.gz", "-czf"}}) {
			Process p;
			try { p = new ProcessBuilder("tar", spec[1], d.resolve(spec[0]).toString(), "-C", d.resolve("src").toString(), "LongModName").redirectErrorStream(true).start(); }
			catch (IOException noTar) { return; }
			p.getInputStream().readAllBytes();
			if (p.waitFor() != 0) return;
			var mods = d.resolve("Mods-" + spec[0]);
			assertEquals(List.of("LongModName"), ArchiveInstaller.install(d.resolve(spec[0]), mods));
			try (var w = Files.walk(mods)) {
				assertTrue(w.anyMatch(x -> x.getFileName().toString().startsWith("file_with_a_long_name_")
						&& readQuiet(x).equals("payload")));
			}
		}
	}
	
	private static String readQuiet(Path p) { try { return Files.readString(p); } catch (IOException e) { return ""; } }
	
	@Test
	void stemHandlesCompoundExtensions() {
		assertEquals("a", ArchiveInstaller.stem("a.tar.gz"));
		assertEquals("a", ArchiveInstaller.stem("a.TGZ"));
		assertEquals("a.b", ArchiveInstaller.stem("a.b.zip"));
		assertEquals("x", ArchiveInstaller.stem("x"));
	}
}

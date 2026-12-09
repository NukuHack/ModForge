package com.nukuhack.modforge.backend.mods;

import org.junit.jupiter.api.Test;

import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.nio.file.*;
import java.util.*;
import java.util.zip.ZipEntry;
import java.util.zip.ZipOutputStream;

import static org.junit.jupiter.api.Assertions.*;

class ConflictScannerTest {
	
	private static void pak(Path file, String... entries) throws IOException {
		Files.createDirectories(file.getParent());
		try (var z = new ZipOutputStream(Files.newOutputStream(file))) {
			for (String e : entries) { z.putNextEntry(new ZipEntry(e)); z.write("x".getBytes(StandardCharsets.UTF_8)); z.closeEntry(); }
		}
	}
	
	private static void manifest(Path modDir, String name) throws IOException {
		Files.createDirectories(modDir);
		Files.writeString(modDir.resolve("mod.manifest"), "<kcd_mod><info><name>" + name + "</name><modid>x</modid></info></kcd_mod>");
	}
	
	/** game/steamapps/common/KCD2 + game/steamapps/workshop/content/1771300 */
	private static Path steam() throws IOException {
		var root = Files.createTempDirectory("mf-steam");
		Files.createDirectories(root.resolve("steamapps/common/KingdomComeDeliverance2/Mods"));
		return root;
	}
	
	@Test
	void findsFilesShippedByTwoMods() throws Exception {
		var game = steam().resolve("steamapps/common/KingdomComeDeliverance2");
		manifest(game.resolve("Mods/alpha_mod"), "Alpha");
		manifest(game.resolve("Mods/beta_mod"), "Beta");
		manifest(game.resolve("Mods/gamma_mod"), "Gamma");
		pak(game.resolve("Mods/alpha_mod/Data/a.pak"), "Libs/Tables/rpg/perk.xml", "Scripts/shared.lua", "only/alpha.txt");
		pak(game.resolve("Mods/beta_mod/Data/b.pak"), "libs\\tables\\rpg\\PERK.xml", "Scripts/Shared.lua");
		pak(game.resolve("Mods/gamma_mod/Data/g.pak"), "unrelated.txt");
		var r = ConflictScanner.scan(ConflictScanner.rootsFor(game), ConflictScanner.manifestOnly());
		assertEquals(Set.of("libs/tables/rpg/perk.xml", "scripts/shared.lua"), r.conflicts.keySet());
		assertEquals(List.of("[Local] Alpha", "[Local] Beta"), r.conflicts.get("scripts/shared.lua"));
		assertEquals(List.of("[Local] Alpha", "[Local] Beta", "[Local] Gamma"), r.modLabels);
		assertEquals(3, r.scannedPaks.size());
	}
	
	@Test
	void sameModTwoPaksSameFileIsNotAConflict() throws Exception {
		var game = steam().resolve("steamapps/common/KingdomComeDeliverance2");
		manifest(game.resolve("Mods/solo"), "Solo");
		pak(game.resolve("Mods/solo/Data/one.pak"), "same.txt");
		pak(game.resolve("Mods/solo/Data/two.pak"), "same.txt");
		var r = ConflictScanner.scan(ConflictScanner.rootsFor(game), ConflictScanner.manifestOnly());
		assertTrue(r.conflicts.isEmpty());
		assertEquals(2, r.scannedPaks.size());
		assertEquals(List.of("[Local] Solo"), r.modLabels);
	}
	
	@Test
	void patchTablePaksPtfFoldersCorruptPaksAndEmptyFoldersAreIgnored() throws Exception {
		var game = steam().resolve("steamapps/common/KingdomComeDeliverance2");
		manifest(game.resolve("Mods/a"), "A"); manifest(game.resolve("Mods/b"), "B");
		pak(game.resolve("Mods/a/Data/tables.pak"), "Libs/Tables/item/item__a.xml", "Libs/Tables/item/text__a.xml");
		pak(game.resolve("Mods/b/Data/tables.pak"), "Libs/Tables/item/item__a.xml");            // would clash, but merged by the game
		pak(game.resolve("Mods/ptf_test/x.pak"), "Libs/Tables/item/real.xml");
		pak(game.resolve("Mods/a/Data/real.pak"), "Libs/Tables/item/real.xml");
		Files.createDirectories(game.resolve("Mods/emptyfolder"));
		Files.write(game.resolve("Mods/b/Data/broken.pak"), "not a zip".getBytes());
		var r = ConflictScanner.scan(ConflictScanner.rootsFor(game), ConflictScanner.manifestOnly());
		assertTrue(r.conflicts.isEmpty(), r.conflicts.toString());
		assertEquals(1, r.warnings.size());
		assertTrue(r.warnings.get(0).contains("broken.pak"));
		assertEquals(List.of("[Local] A"), r.modLabels);
	}
	
	@Test
	void workshopIsFoundFromTheGamePathAndNamesFallBack() throws Exception {
		var steam = steam();
		var game = steam.resolve("steamapps/common/KingdomComeDeliverance2");
		assertTrue(ConflictScanner.workshopDir(game).isEmpty());
		var ws = Files.createDirectories(steam.resolve("steamapps/workshop/content/1771300"));
		assertEquals(ws.toAbsolutePath().normalize(), ConflictScanner.workshopDir(game).get().toAbsolutePath().normalize());
		manifest(game.resolve("Mods/loc"), "Local One");
		pak(game.resolve("Mods/loc/d.pak"), "shared.txt");
		pak(ws.resolve("3443731936/mod.pak"), "shared.txt");               // no manifest, no title → fallback name
		var r = ConflictScanner.scan(ConflictScanner.rootsFor(game), ConflictScanner.manifestOnly());
		assertEquals(List.of("[Local] Local One", "[Workshop] Workshop 3443731936"), r.conflicts.get("shared.txt"));
		assertTrue(ConflictScanner.workshopDir(Path.of("/some/where/else")).isEmpty());
	}
	
	@Test
	void modsWithTheSameDisplayNameStayDistinct() throws Exception {
		var game = steam().resolve("steamapps/common/KingdomComeDeliverance2");
		manifest(game.resolve("Mods/v1"), "Same Name"); manifest(game.resolve("Mods/v2"), "Same Name");
		pak(game.resolve("Mods/v1/a.pak"), "f.txt"); pak(game.resolve("Mods/v2/a.pak"), "f.txt");
		var r = ConflictScanner.scan(ConflictScanner.rootsFor(game), ConflictScanner.manifestOnly());
		assertEquals(List.of("[Local] Same Name {v1}", "[Local] Same Name {v2}"), r.conflicts.get("f.txt"));
	}
	
	@Test
	void whitelistHidesAndReportGroupsFiles() throws Exception {
		var game = steam().resolve("steamapps/common/KingdomComeDeliverance2");
		for (String m : List.of("a", "b", "c")) manifest(game.resolve("Mods/" + m), m.toUpperCase());
		pak(game.resolve("Mods/a/a.pak"), "x/1.txt", "x/2.txt", "y.txt");
		pak(game.resolve("Mods/b/b.pak"), "x/1.txt", "x/2.txt", "y.txt");
		pak(game.resolve("Mods/c/c.pak"), "y.txt");
		var r = ConflictScanner.scan(ConflictScanner.rootsFor(game), ConflictScanner.manifestOnly());
		var all = ConflictReport.of(r, List.of());
		assertEquals(3, all.conflictingFiles);
		assertEquals(3, all.conflictingMods);
		assertEquals(2, all.groups.size());
		assertEquals(List.of("x/1.txt", "x/2.txt"), all.groups.get(0).files());
		var hidden = ConflictReport.of(r, List.of("[Local] C"));
		assertEquals(2, hidden.conflictingFiles);
		assertEquals(1, hidden.hiddenFiles);
		String text = hidden.toText("2026-01-01");
		assertTrue(text.contains("Hidden by whitelist: 1 files"));
		assertTrue(text.contains("Conflict group #1"));
		assertTrue(text.contains("    x/1.txt"));
		var none = ConflictReport.of(r, List.of("[Local] A")).toText("t");
		assertTrue(none.contains("No conflicts detected."));
		assertTrue(none.contains("[Local] A  (whitelisted)"));
	}
	
	@Test
	void prefsRoundTripAndCorruptFile() throws Exception {
		var f = Files.createTempDirectory("mf-cp").resolve("c.properties");
		var p = new ConflictPrefs();
		p.whitelist.addAll(List.of("[Local] A", "[Workshop] Mod With Spaces"));
		p.lookupWorkshopNames = false;
		p.save(f);
		var b = ConflictPrefs.load(f);
		assertEquals(p.whitelist, b.whitelist);
		assertFalse(b.lookupWorkshopNames);
		Files.write(f, new byte[]{(byte) 0xFF, '\\', 'u', 'z'});
		assertTrue(ConflictPrefs.load(f).whitelist.isEmpty());
	}
	
	@Test
	void workshopTitlesAreParsedCachedAndFailSafe() throws Exception {
		var cache = Files.createTempDirectory("mf-wt").resolve("titles.properties");
		int[] calls = {0};
		var wt = new WorkshopTitles(cache, id -> { calls[0]++; if (id.equals("2")) throw new IOException("offline");
			return "<html><title>Steam Workshop::Cool &amp; Nice Mod</title></html>"; });
		assertEquals("Cool & Nice Mod", wt.title("1").get());
		assertEquals("Cool & Nice Mod", wt.title("1").get());
		assertEquals(1, calls[0], "second lookup comes from the cache");
		assertTrue(wt.title("2").isEmpty());
		assertTrue(wt.title("../etc/passwd").isEmpty());
		assertEquals(2, calls[0], "non-numeric ids never reach the network");
		wt.flush();
		var again = new WorkshopTitles(cache, null);
		assertEquals("Cool & Nice Mod", again.title("1").get());
		assertTrue(again.title("99").isEmpty());
		assertTrue(WorkshopTitles.parseTitle("<title>Something else</title>").isEmpty());
	}
}

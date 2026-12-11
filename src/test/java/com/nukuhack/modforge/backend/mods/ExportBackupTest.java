package com.nukuhack.modforge.backend.mods;

import org.junit.jupiter.api.Test;

import java.nio.file.*;
import java.util.List;

import static org.junit.jupiter.api.Assertions.*;

class ExportBackupTest {
	
	@Test
	void backsUpPaksAndManifestButNotStagingAndKeepsOnlyTheNewest() throws Exception {
		var d = Files.createTempDirectory("mf-bk");
		var mod = Files.createDirectories(d.resolve("Mods/my_mod/Data"));
		Files.writeString(mod.resolve("my_mod.pak"), "V1");
		Files.writeString(mod.getParent().resolve("mod.manifest"), "<m/>");
		Files.createDirectories(mod.resolve("_stage/x"));
		Files.writeString(mod.resolve("_stage/x/big.pak"), "STAGED");
		var root = d.resolve("Backups");
		var b1 = ExportBackup.backup(mod.getParent(), root, "my_mod", 2).get();
		assertEquals("V1", Files.readString(b1.resolve("Data/my_mod.pak")));
		assertTrue(Files.exists(b1.resolve("mod.manifest")));
		assertFalse(Files.exists(b1.resolve("Data/_stage")));
		for (int i = 2; i <= 4; i++) {
			Files.writeString(mod.resolve("my_mod.pak"), "V" + i);
			ExportBackup.backup(mod.getParent(), root, "my_mod", 2);
		}
		var kept = ExportBackup.list(root, "my_mod");
		assertEquals(2, kept.size());
		assertEquals("V4", Files.readString(kept.get(0).resolve("Data/my_mod.pak")));
		assertEquals("V3", Files.readString(kept.get(1).resolve("Data/my_mod.pak")));
	}
	
	@Test
	void nothingToBackUpIsNotAnError() throws Exception {
		var d = Files.createTempDirectory("mf-bk2");
		assertTrue(ExportBackup.backup(d.resolve("nope"), d.resolve("B"), "x", 3).isEmpty());
		Files.createDirectories(d.resolve("empty/Data"));
		assertTrue(ExportBackup.backup(d.resolve("empty"), d.resolve("B"), "x", 3).isEmpty());
		assertEquals(List.of(), ExportBackup.list(d.resolve("B"), "x"));
		assertTrue(ExportBackup.backup(d.resolve("empty"), d.resolve("B"), "../../evil", 3).isEmpty());
	}
}

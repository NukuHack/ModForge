package com.nukuhack.modforge.backend.mods;

import org.junit.jupiter.api.Test;

import java.io.IOException;
import java.nio.file.*;
import java.util.List;

import static org.junit.jupiter.api.Assertions.*;

class ModTrashAndIdsTest {
	
	@Test
	void modIdRules() {
		assertTrue(ModIds.isValid("my_mod"));
		assertFalse(ModIds.isValid("MyMod"));
		assertFalse(ModIds.isValid("mod2"));
		assertFalse(ModIds.isValid("new_mod_a1b2"));
		assertFalse(ModIds.isValid("my mod"));
		assertFalse(ModIds.isValid(""));
		assertFalse(ModIds.isValid(null));
		assertFalse(ModIds.isValid("_x"));
		assertFalse(ModIds.isValid("a".repeat(65)));
		assertEquals("my_mod", ModIds.slugify("My Mod 2!"));
		assertEquals("my_mod", ModIds.slugify("1234"));
		assertEquals("nocustomxdot_xp", ModIds.slugify("nocustomxdot25XP"));
		assertTrue(ModIds.isValid(ModIds.slugify("nocustomxdot25XP")));
		for (int i = 0; i < 200; i++) assertTrue(ModIds.isValid(ModIds.generate("New Mod", 8)));
		assertEquals(List.of("A", "b1"), ModIds.invalid(List.of("A", "ok", "b1")));
	}
	
	@Test
	void trashMovesAndRestores() throws Exception {
		var d = Files.createTempDirectory("mf-trash");
		var mods = Files.createDirectories(d.resolve("Mods"));
		var mod = Files.createDirectories(mods.resolve("cool_mod/Data"));
		Files.writeString(mod.resolve("a.pak"), "PAK");
		var trash = d.resolve("Trash");
		var moved = ModTrash.moveToTrash(mods, mods.resolve("cool_mod"), trash);
		assertFalse(Files.exists(mods.resolve("cool_mod")));
		assertEquals("PAK", Files.readString(moved.resolve("Data/a.pak")));
		assertEquals("cool_mod", ModTrash.originalName(moved));
		assertEquals(List.of(moved), ModTrash.list(trash));
		var back = ModTrash.restore(moved, mods);
		assertEquals(mods.resolve("cool_mod"), back);
		assertEquals("PAK", Files.readString(back.resolve("Data/a.pak")));
		assertEquals(List.of(), ModTrash.list(trash));
	}
	
	@Test
	void trashRefusesAnythingThatIsNotADirectModFolder() throws Exception {
		var d = Files.createTempDirectory("mf-trash2");
		var mods = Files.createDirectories(d.resolve("Mods"));
		var outside = Files.createDirectories(d.resolve("precious"));
		Files.writeString(outside.resolve("x.txt"), "keep");
		var nested = Files.createDirectories(mods.resolve("m/sub"));
		assertThrows(IOException.class, () -> ModTrash.moveToTrash(mods, outside, d.resolve("T")));
		assertThrows(IOException.class, () -> ModTrash.moveToTrash(mods, mods.resolve("../precious"), d.resolve("T")));
		assertThrows(IOException.class, () -> ModTrash.moveToTrash(mods, nested, d.resolve("T")));
		assertThrows(IOException.class, () -> ModTrash.moveToTrash(mods, mods, d.resolve("T")));
		try {
			Files.createSymbolicLink(mods.resolve("link"), outside);
			assertThrows(IOException.class, () -> ModTrash.moveToTrash(mods, mods.resolve("link"), d.resolve("T")));
		} catch (UnsupportedOperationException | IOException noSymlinks) { /* e.g. Windows without privilege */ }
		assertEquals("keep", Files.readString(outside.resolve("x.txt")));
	}
	
	@Test
	void sameSecondDeletesDoNotCollideAndRestoreDoesNotOverwrite() throws Exception {
		var d = Files.createTempDirectory("mf-trash3");
		var mods = Files.createDirectories(d.resolve("Mods")); var trash = d.resolve("T");
		Files.createDirectories(mods.resolve("m")); var a = ModTrash.moveToTrash(mods, mods.resolve("m"), trash);
		Files.createDirectories(mods.resolve("m")); var b = ModTrash.moveToTrash(mods, mods.resolve("m"), trash);
		assertFalse(a.equals(b));
		ModTrash.restore(a, mods);
		assertThrows(IOException.class, () -> ModTrash.restore(b, mods));
	}
	
	@Test
	void startingInventoryTable() throws Exception {
		assertEquals(null, StartingInventory.xml(List.of()));
		String xml = StartingInventory.xml(List.of("b_item", "a_item", "a_item", "we\"ird<"));
		assertTrue(xml.contains("<InventoryPreset Name=\"inventory_player_henry\">"));
		assertTrue(xml.indexOf("a_item") < xml.indexOf("b_item"));
		assertEquals(1, xml.split("Name=\"a_item\"", -1).length - 1);
		assertTrue(xml.contains("we&quot;ird&lt;"));
		javax.xml.parsers.DocumentBuilderFactory.newInstance().newDocumentBuilder().parse(new java.io.ByteArrayInputStream(xml.getBytes()));
		var root = Files.createTempDirectory("mf-inv");
		assertTrue(StartingInventory.writeTable(root, "my_mod", List.of("x")));
		assertTrue(Files.isRegularFile(root.resolve("Libs/Tables/item/InventoryPreset__my_mod.xml")));
		assertFalse(StartingInventory.writeTable(root, "other", List.of()));
		var mod = Files.createDirectories(root.resolve("modfolder"));
		StartingInventory.write(mod, List.of("z", "y"));
		assertEquals(java.util.Set.of("y", "z"), StartingInventory.read(mod));
		StartingInventory.write(mod, List.of());
		assertEquals(java.util.Set.of(), StartingInventory.read(mod));
	}
}

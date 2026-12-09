package com.nukuhack.modforge.backend.mods;

import org.junit.jupiter.api.Test;

import java.nio.charset.StandardCharsets;
import java.nio.file.*;
import java.util.List;
import java.util.Set;

import static org.junit.jupiter.api.Assertions.*;

class LoadoutsTest {
	
	@Test
	void fiveSlotsOrderingNoDuplicates() {
		var l = new Loadouts();
		assertEquals(5, Loadouts.SLOTS.size());
		assertTrue(l.add("Savefile 1", "a"));
		assertTrue(l.add("Savefile 1", "b"));
		assertFalse(l.add("Savefile 1", "a"));
		assertTrue(l.move("Savefile 1", "b", -1));
		assertEquals(List.of("b", "a"), l.get("Savefile 1"));
		assertFalse(l.move("Savefile 1", "b", -1));
		assertEquals(List.of(), l.get("Savefile 2"));
		assertThrows(IllegalArgumentException.class, () -> l.add("Savefile 9", "x"));
	}
	
	@Test
	void persistenceRoundTripAndCorruptFile() throws Exception {
		var f = Files.createTempDirectory("mf-lo").resolve("sub/loadouts.properties");
		var l = new Loadouts();
		l.add("Savefile 3", "mod_one"); l.add("Savefile 3", "mod two with spaces"); l.add("Savefile 5", "z");
		l.save(f);
		var back = Loadouts.load(f);
		assertEquals(List.of("mod_one", "mod two with spaces"), back.get("Savefile 3"));
		assertEquals(List.of("z"), back.get("Savefile 5"));
		assertEquals(List.of(), Loadouts.load(f.resolveSibling("missing")).get("Savefile 1"));
		Files.write(f, new byte[]{(byte) 0xFF, '\\', 'u', 'x'});
		assertEquals(List.of(), Loadouts.load(f).get("Savefile 3"));
	}
	
	@Test
	void pruneDropsUnknownMods() {
		var l = new Loadouts();
		l.add("Savefile 1", "keep"); l.add("Savefile 1", "gone"); l.add("Savefile 2", "gone");
		assertEquals(2, l.prune(Set.of("keep")));
		assertEquals(List.of("keep"), l.get("Savefile 1"));
	}
	
	@Test
	void modOrderFileIsWrittenAndReplaced() throws Exception {
		var mods = Files.createTempDirectory("mf-mo").resolve("Mods");
		Loadouts.writeModOrder(mods, List.of("a", "b"));
		assertEquals("a\nb\n", Files.readString(mods.resolve("mod_order.txt"), StandardCharsets.UTF_8));
		Loadouts.writeModOrder(mods, List.of("c"));
		assertEquals("c\n", Files.readString(mods.resolve("mod_order.txt")));
		Loadouts.writeModOrder(mods, List.of());
		assertEquals(0, Files.size(mods.resolve("mod_order.txt")));
		assertFalse(Files.exists(mods.resolve("mod_order.txt.tmp")));
	}
	
	@Test
	void aggregateSumsPerKeyAndOperation() {
		var r = Loadouts.aggregate(List.of(
				new Loadouts.Param("strength", "+", 2), new Loadouts.Param("strength", "+", 3),
				new Loadouts.Param("strength", "*", 1.1), new Loadouts.Param("agility", "+", 1)));
		assertEquals(3, r.size());
		assertEquals(5.0, r.get(0).value());
		assertEquals("*", r.get(1).operation());
	}
}

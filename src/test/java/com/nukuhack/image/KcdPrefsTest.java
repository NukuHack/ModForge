package com.nukuhack.image;

import org.junit.jupiter.api.Test;

import java.nio.file.*;

import static org.junit.jupiter.api.Assertions.*;

class KcdPrefsTest {
	@Test
	void roundTripAndRememberToggle() throws Exception {
		var f = Files.createTempDirectory("mf-kp").resolve("x/kcd.properties");
		var k = new KcdPrefs();
		k.input = "C:\\tex\\in"; k.output = "D:/out"; k.saveRaw = true; k.recursive = true;
		k.save(f);
		var back = KcdPrefs.load(f);
		assertEquals("C:\\tex\\in", back.input);
		assertEquals("D:/out", back.output);
		assertTrue(back.saveRaw);
		assertTrue(back.recursive);
		assertFalse(back.deleteSource);
		k.rememberPaths = false; k.deleteSource = true;
		k.save(f);
		back = KcdPrefs.load(f);
		assertEquals("", back.input);
		assertTrue(back.deleteSource, "options are still remembered");
		assertEquals("", KcdPrefs.load(f.resolveSibling("none")).input);
	}
}

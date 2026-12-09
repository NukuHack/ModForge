package com.nukuhack.modforge.backend.mods;

import org.junit.jupiter.api.Test;

import java.nio.file.*;

import static org.junit.jupiter.api.Assertions.*;

class ValidatorsTest {
	@Test
	void gameDirValidation() throws Exception {
		assertFalse(Validators.gameDirProblems("").isEmpty());
		assertFalse(Validators.gameDirProblems("/definitely/not/here").isEmpty());
		var d = Files.createTempDirectory("mf-gd");
		assertEquals(3, Validators.gameDirProblems(d.toString()).size());
		Files.createDirectories(d.resolve("Data")); Files.createDirectories(d.resolve("Localization"));
		assertEquals(1, Validators.gameDirProblems(d.toString()).size());
		Files.writeString(d.resolve("Data/Tables.pak"), "x");
		assertTrue(Validators.gameDirProblems(d.toString()).isEmpty());
	}
	
	@Test
	void authorNames() {
		assertTrue(Validators.authorNameProblem("  ").isPresent());
		assertEquals("ui_name_henry", Validators.authorNameProblem(" HENRY ").get());
		assertEquals("ui_name_radzig", Validators.authorNameProblem("Sir Radzig the Great").get());
		assertTrue(Validators.authorNameProblem("Nuku").isEmpty());
	}
	
	@Test
	void userModDetection() {
		assertTrue(Validators.isUserMod("Nuku", "Nuku"));
		assertFalse(Validators.isUserMod("Other", "Nuku"));
		assertFalse(Validators.isUserMod("", ""));
		assertFalse(Validators.isUserMod(null, "Nuku"));
	}
}

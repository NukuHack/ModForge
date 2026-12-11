package com.nukuhack.modforge.backend.update;

import org.junit.jupiter.api.Test;

import java.io.IOException;
import java.nio.file.*;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicInteger;

import static org.junit.jupiter.api.Assertions.*;

class UpdateCheckerTest {
	
	private static final String JSON = "{\"url\":\"x\",\"html_url\":\"https:\\/\\/github.com\\/NukuHack\\/ModForge\\/releases\\/tag\\/v0.5.12\",\"tag_name\":\"v0.5.12\",\"name\":\"v0.5.12\"}";
	
	@Test
	void versionComparison() {
		assertTrue(UpdateChecker.isNewer("0.5.9", "v0.5.10"));
		assertTrue(UpdateChecker.isNewer("0.5", "v0.5.1"));
		assertTrue(UpdateChecker.isNewer("0.5.3", "1.0.0"));
		assertFalse(UpdateChecker.isNewer("0.5.12", "v0.5.12"));
		assertFalse(UpdateChecker.isNewer("0.6.0", "v0.5.12"));
		assertFalse(UpdateChecker.isNewer("dev", "v9.9.9"), "dev builds never nag");
		assertFalse(UpdateChecker.isNewer("0.5.1", "nightly"));
		assertFalse(UpdateChecker.isNewer("0.5.1", null));
		assertTrue(UpdateChecker.isNewer("0.5.1", "v0.5.2-rc1"));
	}
	
	@Test
	void parsesGithubJsonAndSurvivesGarbage() {
		var r = UpdateChecker.parseLatest(JSON).get();
		assertEquals("v0.5.12", r.tag());
		assertEquals("https://github.com/NukuHack/ModForge/releases/tag/v0.5.12", r.url());
		assertTrue(UpdateChecker.parseLatest("{}").isEmpty());
		assertTrue(UpdateChecker.parseLatest("<html>rate limited</html>").isEmpty());
		assertEquals("https://github.com/NukuHack/ModForge/releases/latest", UpdateChecker.parseLatest("{\"tag_name\":\"v1\"}").get().url());
	}
	
	@Test
	void checkReturnsOnlyNewerAndNeverThrows() {
		assertTrue(UpdateChecker.check("0.5.1", () -> JSON).isPresent());
		assertTrue(UpdateChecker.check("0.5.12", () -> JSON).isEmpty());
		assertTrue(UpdateChecker.check("0.5.1", () -> { throw new IOException("offline"); }).isEmpty());
		assertTrue(UpdateChecker.check("0.5.1", () -> { throw new IllegalStateException("boom"); }).isEmpty());
	}
	
	@Test
	void notifiesOncePerVersionAndHonoursOptOut() throws Exception {
		var file = Files.createTempDirectory("mf-upd").resolve("update-check.properties");
		var calls = new AtomicInteger();
		for (int i = 0; i < 3; i++) {
			var latch = new CountDownLatch(1);
			UpdateChecker.checkInBackground(file, "0.5.1", () -> JSON, r -> { calls.incrementAndGet(); latch.countDown(); });
			latch.await(i == 0 ? 5 : 1, TimeUnit.SECONDS);
			Thread.sleep(150);
		}
		assertEquals(1, calls.get(), "same release is announced only once");
		var off = new UpdateChecker.State(); off.enabled = false; off.lastNotified = ""; off.save(file);
		UpdateChecker.checkInBackground(file, "0.1", () -> JSON, r -> calls.incrementAndGet());
		Thread.sleep(300);
		assertEquals(1, calls.get(), "disabled → silent");
		assertTrue(UpdateChecker.State.load(file.resolveSibling("none")).enabled);
	}
}

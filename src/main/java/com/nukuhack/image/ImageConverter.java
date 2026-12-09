package com.nukuhack.image;

import java.io.IOException;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.List;
import java.util.concurrent.ExecutionException;
import java.util.concurrent.Executors;
import java.util.concurrent.Future;

/** KCD texture (split DDS) → TIFF. All real work happens in the native library. */
public final class ImageConverter {
	
	private ImageConverter() {}
	
	public static void convertImage(Path filePath, ConversionOptions opts) throws IOException {
		boolean folder = opts.isOutputFolder;
		String out = opts.outputPath == null ? "" : opts.outputPath;
		Path outPath = out.isBlank() ? null : Path.of(out);
		NativeTex.convertKcdTexture(filePath, folder ? outPath : null, folder ? null : outPath,
				opts.saveRawDDS, opts.separateGlossMap, opts.deleteSourceFiles);
	}
	
	/**
	 * Converts every {@code .dds} in a folder in parallel. The returned futures
	 * <b>do</b> carry failures: {@link #awaitAll} rethrows the first one after all files were tried.
	 */
	public static List<Future<?>> batchProcess(Path inputFolder, Path outputFolder, ConversionOptions opts, boolean recursive) throws IOException {
		var files = new ArrayList<Path>();
		try (var walk = recursive ? Files.walk(inputFolder) : Files.walk(inputFolder, 1)) {
			walk.filter(Files::isRegularFile)
					.filter(p -> p.getFileName().toString().toLowerCase().endsWith(".dds"))
					.forEach(files::add);
		}
		var futures = new ArrayList<Future<?>>();
		if (files.isEmpty())
			throw new IOException("No .dds files found in " + inputFolder + (recursive ? " or its subfolders" : ""));
		NativeTex.load(); // fail fast, once, on the calling thread
		try (var pool = Executors.newFixedThreadPool(Math.max(1, Runtime.getRuntime().availableProcessors() - 1))) {
			for (Path file : files) {
				Path destDir = recursive ? outputFolder.resolve(inputFolder.relativize(file.getParent())) : outputFolder;
				futures.add(pool.submit(() -> {
					NativeTex.convertKcdTexture(file, destDir, null, opts.saveRawDDS, opts.separateGlossMap, opts.deleteSourceFiles);
					return null;
				}));
			}
		} // close() waits for completion
		return futures;
	}
	
	public static void awaitAll(List<Future<?>> futures) throws Exception {
		Exception first = null;
		int failed = 0;
		for (var f : futures) {
			try {
				f.get();
			} catch (ExecutionException e) {
				failed++;
				if (first == null) first = e.getCause() instanceof Exception c ? c : e;
			}
		}
		if (first != null)
			throw new IOException(failed + " of " + futures.size() + " textures failed; first error: " + first.getMessage(), first);
	}
}

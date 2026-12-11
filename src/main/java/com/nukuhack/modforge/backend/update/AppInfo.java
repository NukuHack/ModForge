package com.nukuhack.modforge.backend.update;

/** Build information. The version comes from the jar manifest ({@code Implementation-Version}), else "dev". */
public final class AppInfo {
	public static final String REPO = "NukuHack/ModForge";
	
	private AppInfo() {}
	
	public static String version() {
		var v = AppInfo.class.getPackage() == null ? null : AppInfo.class.getPackage().getImplementationVersion();
		return v == null || v.isBlank() ? "dev" : v;
	}
}

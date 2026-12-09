package com.nukuhack.modforge.backend.mods;

import org.junit.jupiter.api.Test;

import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.nio.file.*;
import java.util.*;
import java.util.zip.ZipEntry;
import java.util.zip.ZipOutputStream;

import static org.junit.jupiter.api.Assertions.*;

class ItemSchemaTest {
	
	static final String SWORD = "11111111-1111-4111-8111-111111111111";
	static final String AXE = "22222222-2222-4222-8222-222222222222";
	
	private static final String XSD = """
			<?xml version="1.0"?>
			<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
			 <xs:element name="database"><xs:complexType/></xs:element>
			 <xs:element name="MeleeWeapon"><xs:complexType>
			  <xs:attribute name="Id" type="xs:string" use="required"/>
			  <xs:attribute name="Name" type="xs:NCName" use="required"/>
			  <xs:attribute name="Attack" type="xs:int"/>
			  <xs:attribute name="Weight" type="xs:float"/>
			  <xs:attribute name="IsBreakable" type="xs:boolean"/>
			  <xs:attribute name="Model" type="xs:string"/>
			 </xs:complexType></xs:element>
			 <xs:element name="Armor"><xs:complexType>
			  <xs:attribute name="Id" type="xs:string" use="required"/>
			  <xs:attribute name="Name" type="xs:NCName" use="required"/>
			 </xs:complexType></xs:element>
			</xs:schema>""";
	
	private static String table(String... rows) {
		return "<?xml version=\"1.0\"?><database><ItemClasses version=\"8\">" + String.join("", rows) + "</ItemClasses></database>";
	}
	
	static Path gameDir() throws IOException {
		var dir = Files.createTempDirectory("mf-game");
		Files.createDirectories(dir.resolve("Data"));
		try (var z = new ZipOutputStream(Files.newOutputStream(dir.resolve("Data/Tables.pak")))) {
			put(z, "Libs/Tables/item/item.xsd", XSD);
			put(z, "Libs/Tables/item/item.xml", table(
					"<MeleeWeapon Id=\"" + SWORD + "\" Name=\"sword_a\" Attack=\"10\" Weight=\"1.5\" IsBreakable=\"true\" Model=\"a.cgf\" Surprise=\"7\"/>",
					"<MeleeWeapon Id=\"" + AXE + "\" Name=\"axe_b\" Attack=\"30\" Weight=\"2.5\" IsBreakable=\"false\"/>"));
			put(z, "Libs/Tables/item/item__dlc.xml", table(
					"<MeleeWeapon Id=\"33333333-3333-4333-8333-333333333333\" Name=\"sword_c\" Attack=\"20\" Weight=\"1\"/>"));
			put(z, "Libs/Tables/item/ignored.xml", "<x/>");
			put(z, "Libs/Tables/item/item__broken.xml", "<not xml");
		}
		return dir;
	}
	
	private static void put(ZipOutputStream z, String name, String data) throws IOException {
		z.putNextEntry(new ZipEntry(name)); z.write(data.getBytes(StandardCharsets.UTF_8)); z.closeEntry();
	}
	
	private static Map<String, String> sword(String id, String name, String... kv) {
		var m = new LinkedHashMap<String, String>();
		m.put("Id", id); m.put("Name", name);
		for (int i = 0; i < kv.length; i += 2) m.put(kv[i], kv[i + 1]);
		return m;
	}
	
	@Test
	void catalogReadsSchemaItemsAndRanges() throws Exception {
		var c = ItemCatalog.load(gameDir());
		assertEquals(3, c.size());
		var s = c.schema("MeleeWeapon");
		assertEquals(List.of("Id", "Name"), s.required());
		assertEquals("int", s.attrs.get("Attack").numeric);
		assertEquals(10.0, s.attrs.get("Attack").lo.doubleValue());
		assertEquals(30.0, s.attrs.get("Attack").hi.doubleValue());
		assertEquals("float", s.attrs.get("Weight").numeric);
		assertTrue(s.attrs.get("IsBreakable").isBool());
		assertTrue(s.attrs.containsKey("Surprise"), "attributes seen in vanilla rows are allowed");
		assertEquals("sword_a", c.item(SWORD.toUpperCase()).name());
		assertEquals(AXE, c.byName("AXE_B").guid());
		assertNotNull(c.schema("Armor"));
	}
	
	@Test
	void missingPakOrXsdIsAnErrorNotACrash() throws Exception {
		assertThrows(IOException.class, () -> ItemCatalog.load(Files.createTempDirectory("mf-none")));
		var dir = Files.createTempDirectory("mf-noxsd"); Files.createDirectories(dir.resolve("Data"));
		try (var z = new ZipOutputStream(Files.newOutputStream(dir.resolve("Data/Tables.pak")))) { put(z, "other.txt", "x"); }
		assertThrows(IOException.class, () -> ItemCatalog.load(dir));
	}
	
	@Test
	void validNewItemHasNoIssues() throws Exception {
		var c = ItemCatalog.load(gameDir());
		var issues = ItemValidator.validate("MeleeWeapon", sword("44444444-4444-4444-8444-444444444444", "my_sword", "Attack", "15", "Weight", "1.2", "IsBreakable", "true"), c);
		assertEquals(List.of(), issues);
	}
	
	@Test
	void catchesTheMistakesThatMakeTheGameRejectATable() throws Exception {
		var c = ItemCatalog.load(gameDir());
		var bad = sword("NOT-A-GUID", "bad name!", "Attack", "1.5", "Weight", "heavy", "IsBreakable", "yes", "Bogus", "1");
		var issues = ItemValidator.validate("MeleeWeapon", bad, c);
		var checks = issues.stream().map(ItemValidator.Issue::attribute).toList();
		assertTrue(checks.containsAll(List.of("Id", "Name", "Attack", "Weight", "IsBreakable", "Bogus")), checks.toString());
		assertTrue(ItemValidator.hasErrors(issues));
		assertTrue(ItemValidator.validate("Sandwich", sword(SWORD, "x"), c).get(0).message().contains("not an item type"));
		assertTrue(ItemValidator.validate("MeleeWeapon", sword(SWORD, "x"), null).get(0).check().equals("Game data"));
		var missing = ItemValidator.validate("MeleeWeapon", new LinkedHashMap<>(Map.of("Name", "n")), c);
		assertTrue(missing.stream().anyMatch(i -> i.message().contains("Required attribute 'Id'")));
	}
	
	@Test
	void balanceWarningsAreNotErrors() throws Exception {
		var c = ItemCatalog.load(gameDir());
		var issues = ItemValidator.validate("MeleeWeapon", sword("44444444-4444-4444-8444-444444444444", "op_sword", "Attack", "9999", "Weight", "0.0"), c);
		assertFalse(ItemValidator.hasErrors(issues));
		assertEquals(2, issues.stream().filter(i -> i.severity() == ItemValidator.Severity.WARNING).count());
	}
	
	@Test
	void overridesAndNameClashes() throws Exception {
		var c = ItemCatalog.load(gameDir());
		// overriding the vanilla sword (same GUID & name) is fine
		assertEquals(List.of(), ItemValidator.validate("MeleeWeapon", sword(SWORD, "sword_a", "Attack", "12"), c));
		// but not as a different type
		assertTrue(ItemValidator.hasErrors(ItemValidator.validate("Armor", sword(SWORD, "sword_a"), c)));
		// a NEW item may not reuse a vanilla internal name
		var clash = ItemValidator.validate("MeleeWeapon", sword("55555555-5555-4555-8555-555555555555", "Sword_A"), c);
		assertTrue(clash.stream().anyMatch(i -> i.message().contains("already used")));
	}
	
	@Test
	void duplicatesInsideOneMod() {
		var issues = ItemValidator.validateMod(List.of(sword(SWORD, "a"), sword(SWORD, "b"), sword("66666666-6666-4666-8666-666666666666", "A")));
		assertEquals(2, issues.size());
	}
	
	@Test
	void fieldInfoLabelsAndPriceScale() {
		assertEquals("Stab multiplier", FieldInfo.of("AttackModStab").label());
		assertEquals("Economy", FieldInfo.of("Price").group());
		assertEquals("150", FieldInfo.of("Price").toDisplay("1500"));
		assertEquals("1505", FieldInfo.of("Price").toStored("150.5"));
		assertEquals("Unknown", FieldInfo.of("Unknown").label());
		assertEquals("5", FieldInfo.of("Attack").toDisplay("5"));
		assertEquals("abc", FieldInfo.of("Price").toDisplay("abc"));
	}
}

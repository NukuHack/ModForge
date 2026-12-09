package com.nukuhack.modforge.frontend.pages;

import com.nukuhack.modforge.Util;
import com.nukuhack.modforge.backend.mods.ConflictPrefs;
import com.nukuhack.modforge.backend.mods.ConflictReport;
import com.nukuhack.modforge.backend.mods.ConflictScanner;
import com.nukuhack.modforge.backend.mods.WorkshopTitles;
import com.nukuhack.modforge.frontend.BarManager;
import com.nukuhack.modforge.frontend.MainWindow;
import com.nukuhack.modforge.frontend.Page;
import lombok.extern.slf4j.Slf4j;

import javax.swing.*;
import java.awt.*;
import java.io.File;
import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.time.LocalDateTime;
import java.time.format.DateTimeFormatter;
import java.util.ArrayList;
import java.util.List;
import java.util.TreeSet;

import static com.nukuhack.modforge.frontend.MainWindow.getLocalText;

/**
 * Mod conflict checker: lists files that more than one installed mod (Mods folder + Steam Workshop) ships.
 * Rough guide only – overlapping files are not always incompatible. A whitelist hides known-harmless overlaps.
 */
@Slf4j
public class ConflictsPage extends BasePage {
	
	private final Path prefsFile = Util.getConfigDir().resolve("conflict-checker.properties");
	private final Path titlesFile = Util.getConfigDir().resolve("workshop-titles.properties");
	private ConflictPrefs prefs = ConflictPrefs.load(prefsFile);
	private ConflictScanner.Result last;
	
	private final JButton scanBtn;
	private final JButton whitelistBtn;
	private final JButton exportBtn;
	private final JCheckBox onlineCheck = new JCheckBox(getLocalText("ui_conflicts_lookup_names"), prefs.lookupWorkshopNames);
	private final JLabel modsLabel = new JLabel("-");
	private final JLabel conflictsLabel = new JLabel("-");
	private final JLabel hiddenLabel = new JLabel("-");
	private final JTextArea output = new JTextArea();
	
	public ConflictsPage(MainWindow w) {
		super(w);
		setBorder(BorderFactory.createEmptyBorder(24, 24, 24, 24));
		setLayout(new BorderLayout(0, 16));
		
		JPanel top = new JPanel(new BorderLayout());
		top.setOpaque(false);
		top.add(header("ui_conflicts"), BorderLayout.WEST);
		JPanel actions = new JPanel(new FlowLayout(FlowLayout.RIGHT, 8, 0));
		actions.setOpaque(false);
		onlineCheck.setOpaque(false);
		onlineCheck.setForeground(MainWindow.TEXT);
		actions.add(onlineCheck);
		scanBtn = primaryBtn("ui_conflicts_scan", e -> scan());
		whitelistBtn = primaryBtn("ui_conflicts_whitelist", e -> editWhitelist());
		exportBtn = primaryBtn("ui_conflicts_export", e -> export());
		whitelistBtn.setEnabled(false);
		exportBtn.setEnabled(false);
		actions.add(scanBtn);
		actions.add(whitelistBtn);
		actions.add(exportBtn);
		top.add(actions, BorderLayout.EAST);
		add(top, BorderLayout.NORTH);
		
		JPanel stats = new JPanel(new GridLayout(1, 3, 12, 0));
		stats.setOpaque(false);
		for (var pair : List.of(new Object[]{"ui_conflicts_mods", modsLabel}, new Object[]{"ui_conflicts_found", conflictsLabel},
				new Object[]{"ui_conflicts_hidden", hiddenLabel})) {
			JPanel c = card((String) pair[0]);
			var l = (JLabel) pair[1];
			l.setForeground(MainWindow.TEXT);
			l.setFont(new Font("Roboto", Font.BOLD, 18));
			c.add(l, BorderLayout.CENTER);
			stats.add(c);
		}
		
		output.setEditable(false);
		output.setBackground(MainWindow.SURFACE);
		output.setForeground(MainWindow.TEXT);
		output.setFont(new Font(Font.MONOSPACED, Font.PLAIN, 12));
		output.setText(getLocalText("ui_conflicts_hint"));
		
		JPanel center = new JPanel(new BorderLayout(0, 12));
		center.setOpaque(false);
		center.add(stats, BorderLayout.NORTH);
		center.add(new JScrollPane(output), BorderLayout.CENTER);
		add(center, BorderLayout.CENTER);
	}
	
	@Override
	public void refresh(Page source, Object... input) {
		super.refresh(source, input);
		prefs = ConflictPrefs.load(prefsFile);
		onlineCheck.setSelected(prefs.lookupWorkshopNames);
	}
	
	private void scan() {
		var gameDir = window.getRegistry().userConfig.getGameDir();
		if (gameDir.isBlank()) {
			window.snackbar.show("ui_loadout_no_gamedir", BarManager.Type.WARNING);
			return;
		}
		prefs.lookupWorkshopNames = onlineCheck.isSelected();
		savePrefs();
		scanBtn.setEnabled(false);
		output.setText(getLocalText("ui_conflicts_scanning"));
		var lookup = prefs.lookupWorkshopNames;
		executor.submit(() -> {
			try {
				var titles = new WorkshopTitles(titlesFile, lookup ? WorkshopTitles.http() : null);
				var result = ConflictScanner.scan(ConflictScanner.rootsFor(Path.of(gameDir)), titles.resolver());
				titles.flush();
				SwingUtilities.invokeLater(() -> show(result));
			} catch (RuntimeException e) {
				log.warn("Conflict scan failed: {}", e.getMessage());
				SwingUtilities.invokeLater(() -> {
					scanBtn.setEnabled(true);
					output.setText(e.toString());
					window.snackbar.show("ui_conflicts_failed", BarManager.Type.ERROR, String.valueOf(e.getMessage()));
				});
			}
		});
	}
	
	private void show(ConflictScanner.Result result) {
		last = result;
		scanBtn.setEnabled(true);
		whitelistBtn.setEnabled(true);
		exportBtn.setEnabled(true);
		render();
	}
	
	private void render() {
		var report = ConflictReport.of(last, prefs.whitelist);
		modsLabel.setText(String.valueOf(report.modsScanned));
		conflictsLabel.setText(report.conflictingFiles == 0 ? "0" : report.conflictingMods + " / " + report.conflictingFiles);
		hiddenLabel.setText(String.valueOf(report.hiddenFiles));
		var text = new StringBuilder(report.toText(now()));
		if (! last.warnings.isEmpty()) {
			text.append("\n").append(getLocalText("ui_conflicts_warnings")).append('\n');
			last.warnings.forEach(w -> text.append("  ! ").append(w).append('\n'));
		}
		output.setText(text.toString());
		output.setCaretPosition(0);
	}
	
	private void editWhitelist() {
		if (last == null)
			return;
		var all = new TreeSet<>(last.modLabels);
		all.addAll(prefs.whitelist); // keep entries of mods that are not installed right now
		var model = new DefaultListModel<String>();
		all.forEach(model::addElement);
		var list = new JList<>(model);
		list.setSelectionMode(ListSelectionModel.MULTIPLE_INTERVAL_SELECTION);
		var selected = new ArrayList<Integer>();
		for (int i = 0; i < model.size(); i++)
			if (prefs.whitelist.contains(model.get(i)))
				selected.add(i);
		list.setSelectedIndices(selected.stream().mapToInt(Integer::intValue).toArray());
		var scroll = new JScrollPane(list);
		scroll.setPreferredSize(new Dimension(520, 320));
		var panel = new JPanel(new BorderLayout(0, 8));
		panel.add(new JLabel("<html>" + getLocalText("ui_conflicts_whitelist_help") + "</html>"), BorderLayout.NORTH);
		panel.add(scroll, BorderLayout.CENTER);
		if (JOptionPane.showConfirmDialog(this, panel, getLocalText("ui_conflicts_whitelist"), JOptionPane.OK_CANCEL_OPTION, JOptionPane.PLAIN_MESSAGE) != JOptionPane.OK_OPTION)
			return;
		prefs.whitelist.clear();
		prefs.whitelist.addAll(list.getSelectedValuesList());
		savePrefs();
		render();
	}
	
	private void export() {
		if (last == null)
			return;
		var chooser = new JFileChooser();
		chooser.setSelectedFile(new File("KCD2_Conflicts_" + LocalDateTime.now().format(DateTimeFormatter.ofPattern("yyyy-MM-dd_HHmmss")) + ".txt"));
		if (chooser.showSaveDialog(this) != JFileChooser.APPROVE_OPTION)
			return;
		try {
			Files.writeString(chooser.getSelectedFile().toPath(), ConflictReport.of(last, prefs.whitelist).toText(now()), StandardCharsets.UTF_8);
			window.snackbar.show("ui_conflicts_exported", BarManager.Type.SUCCESS, chooser.getSelectedFile().getName());
		} catch (IOException e) {
			window.snackbar.show("ui_conflicts_failed", BarManager.Type.ERROR, e.getMessage());
		}
	}
	
	private void savePrefs() {
		try {
			prefs.save(prefsFile);
		} catch (IOException e) {
			log.warn("Could not store conflict checker settings: {}", e.getMessage());
		}
	}
	
	private static String now() {
		return LocalDateTime.now().format(DateTimeFormatter.ofPattern("yyyy-MM-dd HH:mm:ss"));
	}
}

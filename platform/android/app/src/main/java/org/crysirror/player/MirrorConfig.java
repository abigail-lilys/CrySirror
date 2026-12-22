// SPDX-License-Identifier: MPL-2.0
package org.crysirror.player;

import android.content.SharedPreferences;
import java.net.URI;
import java.util.ArrayList;
import java.util.Collections;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Set;

/** Mirror registry and URL template expansion for on-demand dynamic core packs. */
final class MirrorConfig {
    static final String DEFAULT_OWNER = "abigail-lilys";
    static final String DEFAULT_REPO = "CrySirror";
    static final String PREF_ACTIVE = "mirror.active";
    static final String PREF_CUSTOM = "mirror.custom";

    static final class Mirror {
        final String id;
        final String label;
        final String template;
        final boolean custom;

        Mirror(String id, String label, String template, boolean custom) {
            this.id = id;
            this.label = label;
            this.template = template;
            this.custom = custom;
        }
    }

    private MirrorConfig() {}

    static List<Mirror> all(SharedPreferences prefs) {
        List<Mirror> list = new ArrayList<>();
        list.add(new Mirror("ghfast", "ghfast.top (CN proxy)", "https://ghfast.top/{url}", false));
        list.add(new Mirror("gh-proxy", "gh-proxy.com (CN proxy)", "https://gh-proxy.com/{url}", false));
        list.add(new Mirror("jsdelivr", "jsDelivr (manifest/CDN)", "https://cdn.jsdelivr.net/gh/{owner}/{repo}@{tag}/{file}", false));
        list.add(new Mirror("direct", "GitHub Releases (Direct)", "{url}", false));
        Set<String> custom = prefs.getStringSet(PREF_CUSTOM, Collections.emptySet());
        int idx = 1;
        for (String template : custom) {
            if (isValidTemplate(template)) {
                list.add(new Mirror("custom-" + idx, "Custom #" + idx, template, true));
                idx++;
            }
        }
        return list;
    }

    static boolean isValidTemplate(String value) {
        if (value == null) return false;
        String trimmed = value.trim();
        if (!trimmed.startsWith("https://") && !trimmed.startsWith("http://")) return false;
        try {
            String probe = expand(trimmed, "https://github.com/example/repo/releases/download/v1/file.zip",
                "example", "repo", "v1", "file.zip");
            URI uri = URI.create(probe);
            return uri.getHost() != null && !uri.getHost().isEmpty();
        } catch (Exception e) {
            return false;
        }
    }

    static String normalizeTemplate(String raw) {
        String trimmed = raw == null ? "" : raw.trim();
        if (trimmed.isEmpty()) return "";
        if (!trimmed.contains("{")) {
            return trimmed.endsWith("/") ? trimmed + "{url}" : trimmed + "/{url}";
        }
        return trimmed;
    }

    static String activeId(SharedPreferences prefs) {
        return prefs.getString(PREF_ACTIVE, "ghfast");
    }

    static void setActive(SharedPreferences prefs, String id) {
        prefs.edit().putString(PREF_ACTIVE, id).apply();
    }

    static boolean addCustom(SharedPreferences prefs, String raw) {
        String template = normalizeTemplate(raw);
        if (!isValidTemplate(template)) return false;
        Set<String> set = new LinkedHashSet<>(prefs.getStringSet(PREF_CUSTOM, Collections.emptySet()));
        set.add(template);
        prefs.edit().putStringSet(PREF_CUSTOM, set).apply();
        // Activate the newly added mirror if possible.
        for (Mirror m : all(prefs)) {
            if (m.custom && m.template.equals(template)) {
                setActive(prefs, m.id);
                break;
            }
        }
        return true;
    }

    /** Returns mirrors ordered with the active mirror first, then remaining fallbacks. */
    static List<Mirror> ordered(SharedPreferences prefs) {
        List<Mirror> all = all(prefs);
        String active = activeId(prefs);
        List<Mirror> result = new ArrayList<>(all.size());
        for (Mirror m : all) if (m.id.equals(active)) result.add(m);
        for (Mirror m : all) if (!m.id.equals(active)) result.add(m);
        return result;
    }

    static String expand(String template, String url, String owner, String repo, String tag, String file) {
        if ("{url}".equals(template)) return url;
        // Skip jsDelivr-style templates when the target URL is a GitHub Release binary
        // without explicit tag/file mapping.
        if (template.contains("{owner}") || template.contains("{file}")) {
            if (tag == null || tag.isEmpty() || file == null || file.isEmpty()) return url;
            return template
                .replace("{owner}", owner)
                .replace("{repo}", repo)
                .replace("{tag}", tag)
                .replace("{file}", file)
                .replace("{url}", url);
        }
        return template.replace("{url}", url);
    }
}

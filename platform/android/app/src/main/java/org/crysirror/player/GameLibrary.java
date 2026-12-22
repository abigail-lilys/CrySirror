// SPDX-License-Identifier: MPL-2.0
package org.crysirror.player;

import android.content.res.ColorStateList;
import android.graphics.*;
import android.graphics.drawable.GradientDrawable;
import android.graphics.drawable.RippleDrawable;
import android.text.TextUtils;
import android.view.*;
import android.widget.*;
import java.util.List;
import java.util.concurrent.Executor;

/** Full-window library. The Activity still owns probing, storage and the player session. */
final class GameLibrary extends LinearLayout {
    private final MainActivity host;
    private final List<String> paths;
    private String detail;
    private final TextView name, counter;
    final TextView status;
    final Button play;
    final View add;
    private final CoverFlow flow;
    private final Paint background = new Paint();

    GameLibrary(MainActivity host, List<String> paths, String initial, Executor worker, boolean list,
        boolean reduced, boolean importing) {
        super(host);
        this.host = host;
        this.paths = paths;
        setOrientation(VERTICAL);
        setGravity(Gravity.CENTER_HORIZONTAL);
        setWillNotDraw(false);
        setPadding(dp(18), 0, dp(18), dp(10));
        LinearLayout header = new LinearLayout(host);
        header.setGravity(Gravity.CENTER_VERTICAL);
        addView(header, new LayoutParams(-1, dp(54)));
        ImageView logo = new ImageView(host);
        logo.setImageResource(R.mipmap.ic_launcher);
        header.addView(logo, dp(29), dp(29));
        TextView brand = label("CrySirror", 18, 0xfff0f6ff);
        brand.setTypeface(Typeface.create("sans-serif-medium", Typeface.NORMAL));
        brand.setPadding(dp(9), 0, dp(12), 0);
        header.addView(brand);
        counter = label("", 13, 0xffa9bcd4);
        counter.setGravity(Gravity.START | Gravity.CENTER_VERTICAL);
        header.addView(counter, new LayoutParams(0, -1, 1));
        add = icon(header, "Open game folder", 0, host::openGameFolder);
        add.setEnabled(!importing);
        View net = icon(header, "Add SMB / NFS game", 2, host::openNetworkGame);
        net.setEnabled(!importing);
        icon(header, "Cores & Mirrors", 3, host::openCoreManager);
        icon(header, "Settings", 1, host::librarySettings);

        FrameLayout stage = new FrameLayout(host);
        addView(stage, new LayoutParams(-1, 0, 1));
        name = label("", 23, Color.WHITE);
        name.setTypeface(Typeface.create("sans-serif-medium", Typeface.NORMAL));
        status = label("", 14, 0xffa5bdd4);
        status.setSingleLine(false);
        status.setMaxLines(2);
        status.setAccessibilityLiveRegion(ACCESSIBILITY_LIVE_REGION_POLITE);
        status.setOnLongClickListener(v -> {
            Toast.makeText(host, detail == null ? status.getText() : detail, Toast.LENGTH_LONG).show();
            return true;
        });
        if (paths.isEmpty()) {
            flow = null;
            LibraryCover empty = new LibraryCover(host);
            empty.bind(0, "CrySirror");
            empty.setOnClickListener(v -> host.openGameFolder());
            empty.setContentDescription("Add your first game");
            stage.addView(empty, new FrameLayout.LayoutParams(-1, -1, Gravity.CENTER));
            stage.addOnLayoutChangeListener((v, l, t, r, b, ol, ot, or, ob) -> {
                int height = Math.min(Math.round((b - t) * .92f), Math.round((r - l) * .78f));
                ViewGroup.LayoutParams p = empty.getLayoutParams();
                if (p.height != height) {
                    p.height = height;
                    p.width = Math.round(height * .645f);
                    empty.setLayoutParams(p);
                }
            });
            name.setText("Add your first game");
            status.setText("Choose a folder to start your library");
        } else if (list) {
            flow = null;
            ListView entries = new ListView(host);
            String[] labels = new String[paths.size()];
            for (int i = 0; i < paths.size(); i++) labels[i] = host.libraryTitle(paths.get(i));
            entries.setAdapter(
                new ArrayAdapter<>(host, android.R.layout.simple_list_item_single_choice, labels));
            entries.setChoiceMode(ListView.CHOICE_MODE_SINGLE);
            int current = Math.max(0, paths.indexOf(initial));
            entries.setItemChecked(current, true);
            entries.setSelection(current);
            entries.setOnItemClickListener(
                (parent, v, i, id) -> host.selectLibraryGame(paths.get(i), false));
            stage.addView(entries);
        } else {
            flow = new CoverFlow(
                host, paths, initial, host::libraryTitle, worker, reduced, new CoverFlow.Listener() {
                    public void select(String path) {
                        host.selectLibraryGame(path, false);
                    }
                    public void play(String path) {
                        host.selectLibraryGame(path, true);
                    }
                });
            stage.addView(flow);
        }

        addView(name, new LayoutParams(-1, -2));
        addView(status, new LayoutParams(-1, -2));
        play = new Button(host);
        play.setAllCaps(false);
        play.setText(paths.isEmpty() ? "Open folder" : "▶   Play");
        play.setTextSize(16);
        play.setTextColor(0xff04121e);
        play.setTypeface(Typeface.create("sans-serif-medium", Typeface.NORMAL));
        GradientDrawable pill = new GradientDrawable(
            GradientDrawable.Orientation.LEFT_RIGHT, new int[] {0xff86f4db, 0xff81d5ff});
        pill.setCornerRadius(dp(24));
        play.setBackground(new RippleDrawable(ColorStateList.valueOf(0x55ffffff), pill, null));
        play.setBackgroundTintList(null);
        play.setPadding(0, 0, 0, 0);
        play.setOnClickListener(v -> {
            if (paths.isEmpty())
                host.openGameFolder();
            else
                host.play();
        });
        LayoutParams button = new LayoutParams(dp(148), dp(44));
        button.topMargin = dp(10);
        addView(play, button);
        ready(!importing && paths.isEmpty());
    }

    void probeError(String error) {
        detail = error;
        status.setText(error.startsWith("no supported game engine recognized")
                ? "Game not recognized. Hold for details."
                : error);
    }

    void select(String path) {
        detail = null;
        name.setText(host.libraryTitle(path));
        counter.setText((paths.indexOf(path) + 1) + "  /  " + paths.size());
        ready(false);
    }

    void detected(String path, String title, String engine) {
        String folder = host.libraryTitle(path);
        name.setText(title.isEmpty() || title.equals(new java.io.File(path).getName()) ? folder : title);
        status.setText(engine);
        ready(true);
    }

    void ready(boolean enabled) {
        play.setEnabled(enabled);
        play.setAlpha(enabled ? 1f : .45f);
    }

    boolean navigate(int key) {
        return flow != null && flow.navigate(key);
    }

    private int dp(int value) {
        return Math.round(value * getResources().getDisplayMetrics().density);
    }

    private TextView label(String text, int size, int color) {
        TextView view = new TextView(host);
        view.setText(text);
        view.setTextSize(size);
        view.setTextColor(color);
        view.setSingleLine();
        view.setEllipsize(TextUtils.TruncateAt.END);
        view.setGravity(Gravity.CENTER);
        return view;
    }

    private View icon(LinearLayout parent, String description, int id, Runnable action) {
        View icon = new View(host) {
            final Paint pen = new Paint(Paint.ANTI_ALIAS_FLAG);
            @Override
            protected void onDraw(Canvas c) {
                pen.setColor(isEnabled() ? 0xffe1eeff : 0x55e1eeff);
                pen.setStrokeCap(Paint.Cap.ROUND);
                pen.setStrokeWidth(dp(2));
                c.translate(getWidth() / 2f, getHeight() / 2f);
                if (id == 0) {
                    c.drawLine(-dp(8), 0, dp(8), 0, pen);
                    c.drawLine(0, -dp(8), 0, dp(8), pen);
                } else if (id == 2) {
                    pen.setStyle(Paint.Style.STROKE);
                    c.drawCircle(0, 0, dp(9), pen);
                    c.drawOval(-dp(4), -dp(9), dp(4), dp(9), pen);
                    c.drawLine(-dp(9), 0, dp(9), 0, pen);
                    pen.setStyle(Paint.Style.FILL);
                } else if (id == 3) {
                    pen.setStyle(Paint.Style.STROKE);
                    c.drawRoundRect(-dp(9), -dp(9), -dp(2), -dp(2), dp(2), dp(2), pen);
                    c.drawRoundRect(dp(2), -dp(9), dp(9), -dp(2), dp(2), dp(2), pen);
                    c.drawRoundRect(-dp(9), dp(2), -dp(2), dp(9), dp(2), dp(2), pen);
                    c.drawRoundRect(dp(2), dp(2), dp(9), dp(9), dp(2), dp(2), pen);
                    pen.setStyle(Paint.Style.FILL);
                } else {
                    for (int i = -1; i <= 1; i++) {
                        int x = i == 0 ? dp(4) : -dp(4), y = i * dp(7);
                        c.drawLine(-dp(10), y, dp(10), y, pen);
                        c.drawCircle(x, y, dp(3), pen);
                    }
                }
            }
        };
        icon.setBackgroundResource(android.R.drawable.list_selector_background);
        icon.setContentDescription(description);
        icon.setTooltipText(description);
        icon.setFocusable(true);
        icon.setOnClickListener(v -> action.run());
        parent.addView(icon, dp(48), dp(48));
        return icon;
    }

    @Override
    protected void onSizeChanged(int w, int h, int oldw, int oldh) {
        super.onSizeChanged(w, h, oldw, oldh);
        if (w > 0 && h > 0)
            background.setShader(new RadialGradient(w * .5f, h * .39f, Math.max(w * .47f, h * .56f),
                new int[] {0xff214868, 0xff11243d, 0xff09101f}, null, Shader.TileMode.CLAMP));
    }

    @Override
    protected void onDraw(Canvas canvas) {
        canvas.drawPaint(background);
    }
}

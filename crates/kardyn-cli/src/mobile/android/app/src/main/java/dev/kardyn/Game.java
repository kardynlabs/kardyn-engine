package dev.kardyn;

import android.app.Activity;
import android.content.res.AssetManager;
import android.os.Build;
import android.os.Bundle;
import android.util.Log;
import android.view.*;
import java.io.*;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.StandardCopyOption;

public final class Game extends Activity implements SurfaceHolder.Callback, Choreographer.FrameCallback {
    static { System.loadLibrary("kardyn_mobile"); }
    private static native long open(String path);
    private static native int attach(long handle, Surface surface, int w, int h, float scale,
        float left, float top, float right, float bottom, int gles);
    private static native void detach(long handle);
    private static native long step(long handle, long nanos);
    private static native void touch(long handle, int id, int phase, float x, float y);
    private static native int contacts(long handle);
    int activeControls() { return contacts(handle); }
    private static native void close(long handle);

    private long handle, start, previous, longest, frames;
    long lastTick;
    SurfaceView view;
    private int width, height;
    private int[] geometry;
    int backend;
    private boolean active, attached;
    private final Choreographer display = Choreographer.getInstance();

    private void unpack(String name, File dest) throws IOException {
        AssetManager assets = getAssets();
        String[] children = assets.list(name);
        if (children != null && children.length > 0) {
            Files.createDirectories(dest.toPath());
            for (String child : children) unpack(name + "/" + child, new File(dest, child));
        } else {
            try (InputStream stream = assets.open(name)) {
                Files.copy(stream, dest.toPath(), StandardCopyOption.REPLACE_EXISTING);
            }
        }
    }

    @Override public void onCreate(Bundle state) {
        super.onCreate(state);
        File root = new File(getFilesDir(), "game");
        try {
            unpack("game", root);
            unpack("entry.txt", new File(getFilesDir(), "entry.txt"));
            String entry = new String(Files.readAllBytes(new File(getFilesDir(), "entry.txt").toPath()), StandardCharsets.UTF_8);
            handle = open(new File(root, entry).getAbsolutePath());
        } catch (IOException error) {
            throw new IllegalStateException("Cannot unpack game", error);
        }
        if (handle == 0) throw new IllegalStateException("Cannot open scene");
        view = new SurfaceView(this);
        view.getHolder().addCallback(this);
        view.setOnTouchListener((v, e) -> input(e));
        view.setOnApplyWindowInsetsListener((v, insets) -> {
            v.post(this::refresh);
            return insets;
        });
        setContentView(view);
    }

    private boolean input(MotionEvent event) {
        if (!attached) return true;
        int action = event.getActionMasked();
        if (action == MotionEvent.ACTION_CANCEL) {
            touch(handle, 0, 4, 0, 0);
        } else if (action == MotionEvent.ACTION_MOVE) {
            for (int i = 0; i < event.getPointerCount(); i++) send(event, i, 1);
        } else if (action == MotionEvent.ACTION_DOWN || action == MotionEvent.ACTION_POINTER_DOWN) {
            send(event, event.getActionIndex(), 0);
        } else if (action == MotionEvent.ACTION_UP || action == MotionEvent.ACTION_POINTER_UP) {
            send(event, event.getActionIndex(), 2);
        }
        return true;
    }

    private void send(MotionEvent event, int i, int phase) {
        touch(handle, event.getPointerId(i), phase, event.getX(i) * width / view.getWidth(),
              event.getY(i) * height / view.getHeight());
    }

    private void stop() {
        display.removeFrameCallback(this);
        if (attached) {
            detach(handle);
            Log.i("Kardyn", "detached tick=" + lastTick);
        }
        attached = false;
        start = previous = longest = frames = 0;
    }

    private void refresh() {
        if (!active || handle == 0 || width <= 0 || height <= 0) return;
        Surface surface = view.getHolder().getSurface();
        if (!surface.isValid()) return;
        int l = 0, t = 0, r = 0, b = 0;
        WindowInsets insets = view.getRootWindowInsets();
        if (insets != null) {
            int[] pos = new int[2];
            view.getLocationInWindow(pos);
            View window = view.getRootView();
            l = Math.max(0, insets.getSystemWindowInsetLeft() - pos[0]);
            t = Math.max(0, insets.getSystemWindowInsetTop() - pos[1]);
            r = Math.max(0, insets.getSystemWindowInsetRight() - window.getWidth() + pos[0] + view.getWidth());
            b = Math.max(0, insets.getSystemWindowInsetBottom() - window.getHeight() + pos[1] + view.getHeight());
            if (Build.VERSION.SDK_INT >= 28 && insets.getDisplayCutout() != null) {
                DisplayCutout cut = insets.getDisplayCutout();
                l = Math.max(l, cut.getSafeInsetLeft() - pos[0]);
                t = Math.max(t, cut.getSafeInsetTop() - pos[1]);
                r = Math.max(r, cut.getSafeInsetRight() - window.getWidth() + pos[0] + view.getWidth());
                b = Math.max(b, cut.getSafeInsetBottom() - window.getHeight() + pos[1] + view.getHeight());
            }
        }
        float density = getResources().getDisplayMetrics().density;
        int[] next = {width, height, l, t, r, b, Float.floatToIntBits(density)};
        if (attached && java.util.Arrays.equals(geometry, next)) return;
        stop();
        geometry = next;
        backend = attach(handle, surface, width, height, density, l, t, r, b,
                             getIntent().getBooleanExtra("gles", false) ? 1 : 0);
        if (backend == 0) throw new IllegalStateException("No compatible graphics backend");
        attached = true;
        Log.i("Kardyn", (backend == 1 ? "Vulkan" : "GLES") + " " + width + "x" + height
              + " scale=" + density + " insets=" + l + "," + t + "," + r + "," + b);
        display.postFrameCallback(this);
    }

    @Override public void doFrame(long nanos) {
        if (!attached) return;
        long tick = step(handle, nanos);
        if (tick == -1) { stop(); refresh(); return; }
        if (tick == -2) throw new IllegalStateException("Scene or renderer failed");
        if (tick >= 0) {
            lastTick = tick;
            if (start == 0) start = previous = nanos;
            longest = Math.max(longest, nanos - previous);
            previous = nanos;
            frames++;
            if (nanos - start >= 5_000_000_000L) {
                Log.i("Kardyn", "tick=" + tick + " fps=" + ((frames - 1) * 1e9 / (nanos - start))
                    + " maxGapMs=" + longest / 1e6);
                start = nanos;
                longest = 0;
                frames = 1;
            }
        }
        display.postFrameCallback(this);
    }

    @Override public void surfaceCreated(SurfaceHolder holder) {}
    @Override public void surfaceChanged(SurfaceHolder holder, int format, int w, int h) {
        width = w;
        height = h;
        refresh();
    }
    @Override public void surfaceDestroyed(SurfaceHolder holder) {
        width = height = 0;
        stop();
    }
    @Override protected void onPause() { active = false; stop(); super.onPause(); }
    @Override protected void onResume() { super.onResume(); active = true; refresh(); }
    @Override protected void onDestroy() { stop(); close(handle); handle = 0; super.onDestroy(); }
}

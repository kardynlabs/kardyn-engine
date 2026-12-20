package dev.kardyn;

import android.app.Activity;
import android.app.AlertDialog;
import android.content.res.AssetManager;
import android.media.AudioAttributes;
import android.media.AudioFormat;
import android.media.AudioTrack;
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
    private static native void mix(long handle, short[] samples, int frames);
    private static native int contacts(long handle);
    int activeControls() { return attached ? contacts(handle) : 0; }
    private static native void close(long handle);

    private long handle, start, previous, longest, frames;
    long lastTick;
    SurfaceView view;
    AlertDialog failure;
    private File entryScene;
    private int width, height;
    int[] geometry;
    private AudioTrack audio;
    private final short[] pcm = new short[8192];
    private long written;
    long played;
    private int head;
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
        view = new SurfaceView(this);
        view.getHolder().addCallback(this);
        view.setOnTouchListener((v, e) -> input(e));
        view.setOnApplyWindowInsetsListener((v, insets) -> {
            v.post(this::refresh);
            return insets;
        });
        setContentView(view);
        startGame();
    }

    private void startGame() {
        if (entryScene == null) {
            File root = new File(getFilesDir(), "game");
            File index = new File(getFilesDir(), "entry.txt");
            try {
                unpack("game", root);
                unpack("entry.txt", index);
                entryScene = new File(root, new String(Files.readAllBytes(index.toPath()), StandardCharsets.UTF_8));
            } catch (IOException error) {
                Log.e("Kardyn", "Cannot unpack game", error);
                showFailure("Couldn’t load the game files");
                return;
            }
        }
        loadScene(entryScene);
    }

    void loadScene(File scene) {
        releaseGame();
        lastTick = 0;
        handle = open(scene.getAbsolutePath());
        if (handle == 0) {
            showFailure("The game couldn’t start");
            return;
        }
        refresh();
    }

    private void releaseGame() {
        stop();
        if (handle != 0) {
            close(handle);
            handle = 0;
        }
    }

    // A hook can fail after mutating the world. Never resume a partially completed tick.
    // Use the platform UI so recovery works even if no scene or surface was created.
    private void showFailure(String title) {
        releaseGame();
        if (failure != null || isFinishing() || isDestroyed()) return;
        failure = new AlertDialog.Builder(this)
            .setTitle(title)
            .setMessage("Restart the game from the beginning or exit.")
            .setCancelable(false)
            .setPositiveButton("Restart", (dialog, which) -> {
                failure = null;
                startGame();
            })
            .setNegativeButton("Exit", (dialog, which) -> finish())
            .show();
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

    private void startAudio() {
        int minBytes = AudioTrack.getMinBufferSize(48000, AudioFormat.CHANNEL_OUT_STEREO,
            AudioFormat.ENCODING_PCM_16BIT);
        if (minBytes <= 0) return;
        try {
            audio = new AudioTrack.Builder()
                .setAudioAttributes(new AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_GAME).build())
                .setAudioFormat(new AudioFormat.Builder().setSampleRate(48000)
                    .setChannelMask(AudioFormat.CHANNEL_OUT_STEREO)
                    .setEncoding(AudioFormat.ENCODING_PCM_16BIT).build())
                .setBufferSizeInBytes(Math.max(minBytes, pcm.length * 2)).build();
            written = played = head = 0;
            audio.play();
        } catch (UnsupportedOperationException | IllegalStateException e) {
            Log.w("Kardyn", "Audio unavailable", e);
            stopAudio();
        }
    }

    // Keep a short queue without blocking the render thread. Playback head wraps at 32 bits.
    private void pumpAudio() {
        if (audio == null) return;
        int next = audio.getPlaybackHeadPosition();
        played += Integer.toUnsignedLong(next - head);
        head = next;
        int frames = (int)Math.min(pcm.length / 2, audio.getBufferSizeInFrames() - (written - played));
        if (frames <= 0) return;
        mix(handle, pcm, frames);
        int count = audio.write(pcm, 0, frames * 2, AudioTrack.WRITE_NON_BLOCKING);
        if (count < 0) {
            Log.w("Kardyn", "Audio write failed " + count);
            stopAudio();
        } else {
            written += count / 2;
        }
    }

    private void stopAudio() {
        if (audio != null) {
            audio.release();
            audio = null;
        }
    }

    private void stop() {
        stopAudio();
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
        if (backend == 0) {
            showFailure("Graphics couldn’t start");
            return;
        }
        attached = true;
        startAudio();
        Log.i("Kardyn", (backend == 1 ? "Vulkan" : "GLES") + " " + width + "x" + height
              + " scale=" + density + " insets=" + l + "," + t + "," + r + "," + b);
        display.postFrameCallback(this);
    }

    @Override public void doFrame(long nanos) {
        if (!attached) return;
        long tick = step(handle, nanos);
        if (tick == -1) { stop(); refresh(); return; }
        if (tick == -2) {
            showFailure("A game error interrupted play");
            return;
        }
        pumpAudio();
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
    @Override protected void onDestroy() {
        if (failure != null) failure.dismiss();
        releaseGame();
        super.onDestroy();
    }
}

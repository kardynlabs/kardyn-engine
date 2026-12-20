package dev.kardyn;

import static org.junit.Assert.*;
import android.content.DialogInterface;
import android.content.Intent;
import android.content.pm.ActivityInfo;
import android.os.SystemClock;
import android.view.MotionEvent;
import android.view.View;
import android.view.ViewGroup;
import androidx.lifecycle.Lifecycle;
import androidx.test.core.app.ActivityScenario;
import androidx.test.core.app.ApplicationProvider;
import androidx.test.ext.junit.runners.AndroidJUnit4;
import java.io.File;
import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.util.function.Predicate;
import org.junit.Test;
import org.junit.runner.RunWith;

@RunWith(AndroidJUnit4.class)
public class GameTest {
    private static void dispatch(View v, long down, int action, int count) {
        float radius = Math.min(48 * v.getResources().getDisplayMetrics().density,
                                Math.min(v.getWidth() * .155f, v.getHeight() * .21f));
        MotionEvent.PointerProperties[] ids = new MotionEvent.PointerProperties[count];
        MotionEvent.PointerCoords[] coords = new MotionEvent.PointerCoords[count];
        for (int i = 0; i < count; ++i) {
            ids[i] = new MotionEvent.PointerProperties();
            ids[i].id = 7 + i;
            ids[i].toolType = MotionEvent.TOOL_TYPE_FINGER;
            coords[i] = new MotionEvent.PointerCoords();
            coords[i].x = (i == 0) ? 2 * radius : v.getWidth() - 1.38f * radius;
            coords[i].y = v.getHeight() - 1.38f * radius;
            coords[i].pressure = 1;
        }
        MotionEvent e = MotionEvent.obtain(down, SystemClock.uptimeMillis(), action, count,
            ids, coords, 0, 0, 1, 1, 0, 0, android.view.InputDevice.SOURCE_TOUCHSCREEN, 0);
        assertTrue(v.dispatchTouchEvent(e));
        e.recycle();
    }

    private static void tap(Game game, boolean pause) {
        int[] g = game.geometry;
        float scale = Float.intBitsToFloat(g[6]);
        float w = g[0] - g[2] - g[4], h = g[1] - g[3] - g[5];
        float r = Math.min(48 * scale, Math.min(w * .155f, h * .21f));
        float x = g[2] + (pause ? w - .8f * r : w / 2);
        float y = g[3] + (pause ? .8f * r : h / 2 + 33 * Math.min(scale, Math.min(w/320, h/200)));
        long now = SystemClock.uptimeMillis();
        for (int action : new int[]{MotionEvent.ACTION_DOWN, MotionEvent.ACTION_UP}) {
            MotionEvent e = MotionEvent.obtain(now, now, action, x, y, 0);
            assertTrue(game.view.dispatchTouchEvent(e));
            e.recycle();
        }
    }

    private static void changeAspect(Game game) {
        int width = game.view.getWidth(), height = game.view.getHeight();
        if (game.getResources().getConfiguration().smallestScreenWidthDp >= 600) {
            // Test a narrower or shorter app window on large displays where the
            // activity can stay in landscape despite an orientation request.
            ViewGroup.LayoutParams size = game.view.getLayoutParams();
            if (width > height) size.width = height * 2 / 3;
            else size.height = width * 2 / 3;
            game.view.setLayoutParams(size);
        } else {
            game.setRequestedOrientation(width < height ?
                ActivityInfo.SCREEN_ORIENTATION_LANDSCAPE : ActivityInfo.SCREEN_ORIENTATION_PORTRAIT);
        }
    }

    private void exercise(boolean gles) {
        Intent intent = new Intent(ApplicationProvider.getApplicationContext(), Game.class);
        intent.putExtra("gles", gles);
        try (ActivityScenario<Game> scenario = ActivityScenario.launch(intent)) {
            SystemClock.sleep(4000);
            int[] original = new int[2];
            long[] tick = new long[1], down = new long[1];
            scenario.onActivity(g -> {
                assertTrue(g.lastTick > 0);
                assertTrue("AudioTrack played one second of PCM", g.played >= 48000);
                tap(g, true);
            });
            SystemClock.sleep(400);
            scenario.onActivity(g -> tick[0] = g.lastTick);
            SystemClock.sleep(400);
            scenario.onActivity(g -> {
                assertEquals("paused", tick[0], g.lastTick);
                tap(g, false);
            });
            SystemClock.sleep(400);
            scenario.onActivity(g -> {
                assertTrue("resumed", g.lastTick > tick[0]);
                if (gles) assertEquals(2, g.backend);
                original[0] = g.view.getWidth();
                original[1] = g.view.getHeight();
                tick[0] = g.lastTick;
                long now = down[0] = SystemClock.uptimeMillis();
                dispatch(g.view, now, MotionEvent.ACTION_DOWN, 1);
                dispatch(g.view, now, MotionEvent.ACTION_POINTER_DOWN | (1 << MotionEvent.ACTION_POINTER_INDEX_SHIFT), 2);
            });
            SystemClock.sleep(350);
            scenario.onActivity(g -> {
                assertTrue(g.lastTick > tick[0]);
                assertEquals(3, g.activeControls());
                dispatch(g.view, down[0], MotionEvent.ACTION_POINTER_UP | (1 << MotionEvent.ACTION_POINTER_INDEX_SHIFT), 2);
                assertEquals(1, g.activeControls());
                dispatch(g.view, down[0], MotionEvent.ACTION_CANCEL, 1);
                assertEquals(0, g.activeControls());
                long now = SystemClock.uptimeMillis();
                dispatch(g.view, now, MotionEvent.ACTION_DOWN, 1);
                dispatch(g.view, now, MotionEvent.ACTION_POINTER_DOWN | (1 << MotionEvent.ACTION_POINTER_INDEX_SHIFT), 2);
                assertEquals(3, g.activeControls());
                changeAspect(g);
            });
            SystemClock.sleep(3000);
            scenario.onActivity(g -> {
                assertTrue(g.lastTick > tick[0]);
                assertTrue((original[0] < original[1]) != (g.view.getWidth() < g.view.getHeight()));
                assertEquals(0, g.activeControls());
            });
            scenario.moveToState(Lifecycle.State.CREATED);
            scenario.onActivity(g -> tick[0] = g.lastTick);
            SystemClock.sleep(500);
            scenario.onActivity(g -> assertEquals(tick[0], g.lastTick));
            scenario.moveToState(Lifecycle.State.RESUMED);
            SystemClock.sleep(gles ? 5500 : 62000);
            scenario.onActivity(g -> assertTrue(g.lastTick > tick[0]));
        }
    }

    private static void await(ActivityScenario<Game> scenario, String message, Predicate<Game> check) {
        long deadline = SystemClock.uptimeMillis() + 10000;
        boolean[] ready = {false};
        do {
            scenario.onActivity(g -> ready[0] = check.test(g));
            if (ready[0]) return;
            SystemClock.sleep(50);
        } while (SystemClock.uptimeMillis() < deadline);
        fail(message);
    }

    private static File failingScene(String script) throws IOException {
        File cache = ApplicationProvider.getApplicationContext().getCacheDir();
        File dir = Files.createTempDirectory(cache.toPath(), "fault").toFile();
        File scene = new File(dir, "scene.toml");
        String spec = "[scene]\nname = \"fault\"\nmode = \"2d\"\nseed = 1\n"
            + "[[scripts]]\npath = \"script.ts\"\n"
            + "[[entities]]\nname = \"player\"\n";
        Files.write(scene.toPath(), spec.getBytes(StandardCharsets.UTF_8));
        Files.write(new File(dir, "script.ts").toPath(), script.getBytes(StandardCharsets.UTF_8));
        return scene;
    }

    private static void checkRecovery(String script, boolean inFrame) throws IOException {
        File scene = failingScene(script);
        try (ActivityScenario<Game> scenario = ActivityScenario.launch(Game.class)) {
            await(scenario, "bundled game did not start", g -> g.lastTick > 0);
            scenario.onActivity(g -> g.loadScene(scene));
            await(scenario, "missing recovery dialog", g -> g.failure != null && g.failure.isShowing());
            long[] stopped = new long[2];
            scenario.onActivity(g -> {
                assertEquals(inFrame, g.lastTick > 0);
                assertEquals(0, g.activeControls());
                stopped[0] = g.lastTick;
                stopped[1] = g.played;
                changeAspect(g);
            });
            scenario.moveToState(Lifecycle.State.CREATED);
            scenario.moveToState(Lifecycle.State.RESUMED);
            SystemClock.sleep(400);
            scenario.onActivity(g -> {
                assertEquals(stopped[0], g.lastTick);
                assertEquals(stopped[1], g.played);
                assertTrue(g.failure.isShowing());
                g.failure.getButton(DialogInterface.BUTTON_POSITIVE).performClick();
            });
            await(scenario, "restart did not restore rendering and audio",
                g -> g.failure == null && g.lastTick > 10 && g.played > 4800);
            scenario.onActivity(g -> {
                assertEquals(0, g.activeControls());
                tap(g, true);
            });
            SystemClock.sleep(400);
            scenario.onActivity(g -> stopped[0] = g.lastTick);
            SystemClock.sleep(250);
            scenario.onActivity(g -> {
                assertEquals("pause after restart", stopped[0], g.lastTick);
                tap(g, false);
            });
            await(scenario, "resume after restart", g -> g.lastTick > stopped[0]);
        }
    }

    @Test public void malformedScript() throws IOException {
        checkRecovery("export function onInit( {", false);
    }

    @Test public void hookTimeout() throws IOException {
        checkRecovery("export function onFixedUpdate(w) { if (w.tick === 16) { while (true) {} } }", true);
    }

    @Test public void initException() throws IOException {
        checkRecovery("export function onInit() { throw new Error('init failure'); }", false);
    }

    @Test public void updateException() throws IOException {
        checkRecovery("export function onFixedUpdate(w) { if (w.tick === 16) throw new Error('update failure'); }", true);
    }

    @Test public void updateAssertion() throws IOException {
        checkRecovery("export function onFixedUpdate(w) { w.assert(w.tick < 16, 'test assertion'); }", true);
    }

    @Test public void defaultBackend() { exercise(false); }
    @Test public void glesBackend() { exercise(true); }
}

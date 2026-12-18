package dev.kardyn;

import static org.junit.Assert.*;
import android.content.Intent;
import android.content.pm.ActivityInfo;
import android.os.SystemClock;
import android.view.MotionEvent;
import android.view.View;
import androidx.lifecycle.Lifecycle;
import androidx.test.core.app.ActivityScenario;
import androidx.test.core.app.ApplicationProvider;
import androidx.test.ext.junit.runners.AndroidJUnit4;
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

    private void exercise(boolean gles) {
        Intent intent = new Intent(ApplicationProvider.getApplicationContext(), Game.class);
        intent.putExtra("gles", gles);
        try (ActivityScenario<Game> scenario = ActivityScenario.launch(intent)) {
            SystemClock.sleep(4000);
            int[] original = new int[2];
            long[] tick = new long[1];
            scenario.onActivity(g -> {
                assertTrue(g.lastTick > 0);
                if (gles) assertEquals(2, g.backend);
                original[0] = g.view.getWidth();
                original[1] = g.view.getHeight();
                tick[0] = g.lastTick;
                long now = SystemClock.uptimeMillis();
                dispatch(g.view, now, MotionEvent.ACTION_DOWN, 1);
                dispatch(g.view, now, MotionEvent.ACTION_POINTER_DOWN | (1 << MotionEvent.ACTION_POINTER_INDEX_SHIFT), 2);
            });
            SystemClock.sleep(350);
            scenario.onActivity(g -> {
                assertTrue(g.lastTick > tick[0]);
                assertEquals(3, g.activeControls());
                dispatch(g.view, SystemClock.uptimeMillis(), MotionEvent.ACTION_CANCEL, 2);
                assertEquals(0, g.activeControls());
                g.setRequestedOrientation(original[0] < original[1] ?
                    ActivityInfo.SCREEN_ORIENTATION_LANDSCAPE : ActivityInfo.SCREEN_ORIENTATION_PORTRAIT);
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

    @Test public void defaultBackend() { exercise(false); }
    @Test public void glesBackend() { exercise(true); }
}

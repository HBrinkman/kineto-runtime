package app.kineto.runtime

import android.app.Activity
import android.graphics.Bitmap
import android.os.Handler
import android.os.HandlerThread
import android.os.SystemClock
import android.view.PixelCopy
import android.view.SurfaceView
import android.view.View
import android.widget.FrameLayout
import androidx.test.core.app.ActivityScenario
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith

/** [KinetoPlayerView] in a real window: it draws, and it keeps drawing. */
@RunWith(AndroidJUnit4::class)
class PlayerViewTest {
    class HostActivity : Activity()

    private val assets = InstrumentationRegistry.getInstrumentation().context.assets
    private val frames = AtomicInteger()

    private fun load() = KinetoPlayer.load(
        assets.open("engine/kineto_engine/tests/fixtures/sounds_demo.kvk").use { it.readBytes() },
    )

    private fun ActivityScenario<HostActivity>.show(player: KinetoPlayer): KinetoPlayerView {
        lateinit var view: KinetoPlayerView
        onActivity { activity ->
            view = KinetoPlayerView(activity).also {
                it.player = player
                it.onFrame = { frames.incrementAndGet() }
            }
            activity.setContentView(FrameLayout(activity).apply { addView(view, 400, 400) })
        }
        return view
    }

    private fun awaitFrames(view: KinetoPlayerView, count: Int) {
        val target = frames.get() + count
        val deadline = SystemClock.uptimeMillis() + 20_000
        while (frames.get() < target && SystemClock.uptimeMillis() < deadline) Thread.sleep(20)
        assertTrue("no $count more frames; last error: ${view.lastError}", frames.get() >= target)
        assertNull(view.lastError)
    }

    @Test
    fun drawsAndKeepsDrawingThroughANewSize() {
        load().use { player ->
            ActivityScenario.launch(HostActivity::class.java).use { scenario ->
                val view = scenario.show(player)
                awaitFrames(view, 10)
                colours(view).let { assertTrue("the surface shows only $it", it.size > 1) }

                for (size in listOf(300, 520)) {
                    scenario.onActivity {
                        view.layoutParams = view.layoutParams.apply { width = size; height = size }
                    }
                    awaitFrames(view, 10)
                }
                scenario.onActivity { view.player = null }
            }
        }
    }

    @Test
    fun aFrameThatFailsDoesNotEndTheAnimation() {
        load().use { player ->
            ActivityScenario.launch(HostActivity::class.java).use { scenario ->
                val view = scenario.show(player)
                awaitFrames(view, 5)
                val draw = view.draw
                val refused = AtomicInteger()
                val refuse: (KinetoPlayer, Long) -> Unit = { _, _ ->
                    refused.incrementAndGet()
                    throw KinetoRuntimeException(KinetoStatus.RENDER_FAILED, "refused")
                }

                scenario.onActivity {
                    view.draw = { player, surface ->
                        if (refused.get() < 5) refuse(player, surface) else draw(player, surface)
                    }
                }
                awaitFrames(view, 10)
                assertEquals(5, refused.get())

                // A surface that never draws again is given up on, and says so.
                scenario.onActivity { view.draw = refuse }
                Thread.sleep(3_000)
                val attempts = refused.get()
                assertTrue("gave up after $attempts", attempts in 60..70)
                Thread.sleep(300)
                assertEquals(attempts, refused.get())
                assertEquals("refused", view.lastError)

                // A new size is a new chance.
                scenario.onActivity {
                    view.draw = draw
                    view.layoutParams = view.layoutParams.apply { width = 300; height = 300 }
                }
                awaitFrames(view, 10)
                scenario.onActivity { view.player = null }
            }
        }
    }

    @Test
    fun startsAgainAfterItsSurfaceWasTakenAway() {
        load().use { player ->
            ActivityScenario.launch(HostActivity::class.java).use { scenario ->
                val view = scenario.show(player)
                awaitFrames(view, 5)
                repeat(3) {
                    scenario.onActivity { view.surface().visibility = View.GONE }
                    InstrumentationRegistry.getInstrumentation().waitForIdleSync()
                    scenario.onActivity { view.surface().visibility = View.VISIBLE }
                    awaitFrames(view, 5)
                }
                scenario.onActivity { view.player = null }
            }
        }
    }

    @Test
    fun aViewRemovedBeforeItsFirstFrameLeavesNothingBehind() {
        load().use { player ->
            ActivityScenario.launch(HostActivity::class.java).use { scenario ->
                repeat(5) {
                    scenario.show(player)
                    scenario.onActivity { it.setContentView(View(it)) }
                }
                val view = scenario.show(player)
                awaitFrames(view, 5)
                scenario.onActivity { view.player = null }
            }
        }
    }

    private fun KinetoPlayerView.surface() = getChildAt(0) as SurfaceView

    /** How many different colours the surface shows. */
    private fun colours(view: KinetoPlayerView): Set<String> {
        val bitmap = Bitmap.createBitmap(view.width, view.height, Bitmap.Config.ARGB_8888)
        val thread = HandlerThread("pixels").apply { start() }
        val copied = CountDownLatch(1)
        var result = -1
        PixelCopy.request(view.surface(), bitmap, { result = it; copied.countDown() }, Handler(thread.looper))
        assertTrue(copied.await(10, TimeUnit.SECONDS))
        thread.quitSafely()
        assertEquals(PixelCopy.SUCCESS, result)
        val pixels = IntArray(bitmap.width * bitmap.height)
        bitmap.getPixels(pixels, 0, bitmap.width, 0, 0, bitmap.width, bitmap.height)
        return pixels.map { Integer.toHexString(it) }.toSet()
    }
}

package app.kineto.runtime

import android.app.Activity
import android.graphics.Bitmap
import android.os.Handler
import android.os.HandlerThread
import android.os.Looper
import android.os.SystemClock
import android.view.PixelCopy
import android.view.SurfaceView
import android.view.TextureView
import android.view.View
import android.view.ViewGroup
import android.widget.FrameLayout
import androidx.test.core.app.ActivityScenario
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import androidx.test.runner.lifecycle.ActivityLifecycleMonitorRegistry
import androidx.test.runner.lifecycle.Stage
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger
import kotlin.math.abs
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

    /**
     * [ActivityScenario.onActivity] first waits for an idle main thread, which a playing
     * animation never gives on an emulator slower than its own display.
     */
    private fun ActivityScenario<HostActivity>.onMain(block: (HostActivity) -> Unit) =
        InstrumentationRegistry.getInstrumentation().runOnMainSync {
            block(
                ActivityLifecycleMonitorRegistry.getInstance()
                    .getActivitiesInStage(Stage.RESUMED).filterIsInstance<HostActivity>().single(),
            )
        }

    /** Closing waits for an idle main thread too, so whatever plays is taken away first. */
    private fun inWindow(test: (ActivityScenario<HostActivity>) -> Unit) =
        ActivityScenario.launch(HostActivity::class.java).use { scenario ->
            try {
                test(scenario)
            } finally {
                scenario.onMain { it.setContentView(View(it)) }
            }
        }

    private fun load(name: String = "sounds_demo") = KinetoPlayer.load(
        assets.open("engine/kineto_engine/tests/fixtures/$name.kvk").use { it.readBytes() },
    )

    private fun ActivityScenario<HostActivity>.show(player: KinetoPlayer): KinetoPlayerView {
        lateinit var view: KinetoPlayerView
        onMain { activity ->
            view = KinetoPlayerView(activity).also {
                it.player = player
                it.onFrame = { frames.incrementAndGet() }
            }
            activity.setContentView(
                FrameLayout(activity).apply {
                    setBackgroundColor(BEHIND)
                    // Below the title bar, which lies over the content.
                    addView(view, FrameLayout.LayoutParams(400, 400).apply { topMargin = 600 })
                },
            )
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
            inWindow { scenario ->
                val view = scenario.show(player)
                awaitFrames(view, 10)
                colours(view).let { assertTrue("the surface shows only $it", it.size > 1) }

                for (size in listOf(300, 520)) {
                    scenario.onMain {
                        view.layoutParams = view.layoutParams.apply { width = size; height = size }
                    }
                    awaitFrames(view, 10)
                }
                scenario.onMain { view.player = null }
            }
        }
    }

    @Test
    fun aFrameThatFailsDoesNotEndTheAnimation() {
        load().use { player ->
            inWindow { scenario ->
                val view = scenario.show(player)
                val errors = mutableListOf<KinetoRuntimeException>()
                view.onError = { errors += it }
                awaitFrames(view, 5)
                val draw = view.draw
                val refused = AtomicInteger()
                val refuse: (KinetoPlayer, Long) -> Unit = { _, _ ->
                    refused.incrementAndGet()
                    throw KinetoRuntimeException(KinetoStatus.RENDER_FAILED, "refused")
                }

                scenario.onMain {
                    view.draw = { player, surface ->
                        if (refused.get() < 5) refuse(player, surface) else draw(player, surface)
                    }
                }
                awaitFrames(view, 10)
                assertEquals(5, refused.get())
                assertEquals(listOf("refused"), errors.map { it.message })

                // A surface that never draws again is given up on, and says so.
                scenario.onMain { view.draw = refuse }
                Thread.sleep(3_000)
                val attempts = refused.get()
                assertTrue("gave up after $attempts", attempts in 60..70)
                Thread.sleep(300)
                assertEquals(attempts, refused.get())
                assertEquals("refused", view.lastError)
                assertEquals("told once per failure, not per frame", 2, errors.size)

                // A new size is a new chance.
                scenario.onMain {
                    view.draw = draw
                    view.layoutParams = view.layoutParams.apply { width = 300; height = 300 }
                }
                awaitFrames(view, 10)
                scenario.onMain { view.player = null }
            }
        }
    }

    @Test
    fun startsAgainAfterItsSurfaceWasTakenAway() {
        for (name in listOf("background_opaque", "background_off")) {
            load(name).use { player ->
                inWindow { scenario ->
                    val view = scenario.show(player)
                    awaitFrames(view, 5)
                    repeat(3) {
                        lateinit var parent: ViewGroup
                        scenario.onMain {
                            parent = view.parent as ViewGroup
                            parent.removeView(view)
                        }
                        val drawn = frames.get()
                        SystemClock.sleep(200)
                        assertEquals("$name draws while it is nowhere", drawn, frames.get())
                        scenario.onMain { parent.addView(view) }
                        awaitFrames(view, 5)
                    }
                    scenario.onMain { view.player = null }
                }
            }
        }
    }

    @Test
    fun aViewRemovedBeforeItsFirstFrameLeavesNothingBehind() {
        load().use { player ->
            inWindow { scenario ->
                repeat(5) {
                    scenario.show(player)
                    scenario.onMain { it.setContentView(View(it)) }
                }
                val view = scenario.show(player)
                awaitFrames(view, 5)
                scenario.onMain { view.player = null }
            }
        }
    }

    /** The colour on the screen itself at the top left of [view], where only background is. */
    private fun shownInCorner(view: KinetoPlayerView): Int {
        SystemClock.sleep(500)
        val at = IntArray(2).also(view::getLocationOnScreen)
        val screen = InstrumentationRegistry.getInstrumentation().uiAutomation.takeScreenshot()
        return screen.copy(Bitmap.Config.ARGB_8888, false).getPixel(at[0] + 8, at[1] + 8)
    }

    private fun assertColour(expected: Int, actual: Int) {
        val close = listOf(16, 8, 0).all { abs((expected shr it and 255) - (actual shr it and 255)) <= 4 }
        assertTrue("${Integer.toHexString(actual)} instead of ${Integer.toHexString(expected)}", close)
    }

    @Test
    fun whatIsBehindATransparentDocumentShowsThrough() {
        inWindow { scenario ->
            for (name in listOf("background_off", "background_half", "background_opaque", "background_off")) {
                load(name).use { player ->
                    val view = scenario.show(player)
                    awaitFrames(view, 5)
                    val (r, g, b, a) = player.backgroundColor()
                    fun over(colour: Int, shift: Int) =
                        (colour * a + (BEHIND shr shift and 255) * (255 - a)) / 255 shl shift
                    assertEquals(name, a == 255, view.getChildAt(0) is SurfaceView)
                    assertColour(over(r, 16) or over(g, 8) or over(b, 0), shownInCorner(view))
                    scenario.onMain { view.player = null }
                }
            }
        }
    }

    @Test
    fun oneViewSwitchesBetweenAnOpaqueAndATransparentDocument() {
        load("background_opaque").use { opaque ->
            load("background_off").use { transparent ->
                inWindow { scenario ->
                    val view = scenario.show(opaque)
                    for (player in listOf(opaque, transparent, opaque, transparent)) {
                        scenario.onMain { view.player = player }
                        awaitFrames(view, 5)
                    }
                    assertColour(BEHIND, shownInCorner(view))
                    scenario.onMain { view.player = null }
                }
            }
        }
    }

    /** A TextureView keeps its surface when hidden, so the view itself has to stop. */
    @Test
    fun aHiddenViewStandsStill() {
        for (name in listOf("background_off", "background_opaque")) {
            load(name).use { player ->
                inWindow { scenario ->
                    val view = scenario.show(player)
                    awaitFrames(view, 5)
                    scenario.onMain { view.visibility = View.GONE }
                    SystemClock.sleep(200)
                    val drawn = frames.get()
                    SystemClock.sleep(500)
                    assertEquals(name, drawn, frames.get())
                    scenario.onMain { view.visibility = View.VISIBLE }
                    awaitFrames(view, 5)

                    // Scrolled out of sight it may go on, but must not hold up the app.
                    scenario.onMain { view.translationX = 5_000f }
                    SystemClock.sleep(500)
                    val started = SystemClock.uptimeMillis()
                    InstrumentationRegistry.getInstrumentation().runOnMainSync {}
                    assertTrue(name, SystemClock.uptimeMillis() - started < 500)
                    scenario.onMain { view.translationX = 0f }
                    awaitFrames(view, 5)
                    scenario.onMain { view.player = null }
                }
            }
        }
    }

    /** Android stops the previous activity, among others, only when the main thread is idle. */
    @Test
    fun aPlayingAnimationLeavesTheMainThreadMomentsToRest() {
        load("background_off").use { player ->
            inWindow { scenario ->
                val view = scenario.show(player)
                awaitFrames(view, 5)
                val rested = CountDownLatch(2)
                scenario.onMain { Looper.myQueue().addIdleHandler { rested.countDown(); rested.count > 0 } }
                assertTrue("never idle", rested.await(10, TimeUnit.SECONDS))
            }
        }
    }

    private fun KinetoPlayerView.surface(): View = getChildAt(0)

    /** How many different colours the surface shows. */
    private fun colours(view: KinetoPlayerView): Set<String> {
        val texture = view.surface() as? TextureView
        if (texture != null) {
            lateinit var shown: Bitmap
            InstrumentationRegistry.getInstrumentation().runOnMainSync { shown = texture.bitmap!! }
            return coloursOf(shown)
        }
        val bitmap = Bitmap.createBitmap(view.width, view.height, Bitmap.Config.ARGB_8888)
        val thread = HandlerThread("pixels").apply { start() }
        val copied = CountDownLatch(1)
        var result = -1
        PixelCopy.request(view.surface() as SurfaceView, bitmap, { result = it; copied.countDown() }, Handler(thread.looper))
        assertTrue(copied.await(10, TimeUnit.SECONDS))
        thread.quitSafely()
        assertEquals(PixelCopy.SUCCESS, result)
        return coloursOf(bitmap)
    }

    private fun coloursOf(bitmap: Bitmap): Set<String> {
        val pixels = IntArray(bitmap.width * bitmap.height)
        bitmap.getPixels(pixels, 0, bitmap.width, 0, 0, bitmap.width, bitmap.height)
        return pixels.map { Integer.toHexString(it) }.toSet()
    }

    private companion object {
        const val BEHIND = 0xFF20C0A0.toInt()
    }
}

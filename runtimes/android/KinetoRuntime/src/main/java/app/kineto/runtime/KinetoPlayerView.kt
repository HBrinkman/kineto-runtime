package app.kineto.runtime

import android.content.Context
import android.os.Handler
import android.os.Looper
import android.view.Choreographer
import android.view.Gravity
import android.view.MotionEvent
import android.view.SurfaceHolder
import android.view.SurfaceView
import android.widget.FrameLayout
import android.widget.TextView
import java.util.concurrent.Executors

/**
 * Plays a [KinetoPlayer] on a surface and delivers touch to it.
 *
 * Main thread only, like any view. The view does not own the player: closing it is
 * the host's job, and closing it while attached stops the frame loop and reports
 * through [lastError] rather than crashing.
 */
class KinetoPlayerView(context: Context) : FrameLayout(context), SurfaceHolder.Callback {
    var player: KinetoPlayer? = null
        set(value) {
            if (field !== value) silenceAudio()
            field = value
            pointerDown = false
            failedFrames = 0
            report(if (value == null) "Kineto runtime: no player loaded" else null)
            renderFrame()
            syncFrameLoop()
        }

    /**
     * Whether this view moves the player on every frame.
     *
     * False freezes everything, state machines included, whatever [KinetoPlayer.play]
     * says: use it to hold a frame, or to call [KinetoPlayer.advance] yourself. To
     * start with only the timeline standing still, call [KinetoPlayer.pause] and leave
     * this true.
     */
    var autoplay: Boolean = true
        set(value) {
            field = value
            syncFrameLoop()
        }

    /** After each successful frame, for a host polling state or pumping audio. */
    var onFrame: (() -> Unit)? = null

    /** With the number of listeners a touch fired, 0 when it could not be delivered. */
    var onPointerEvent: ((KinetoPlayer.PointerEvent, Int) -> Unit)? = null

    /**
     * Plays the sounds the machine fires. Null by default: a `.kvk` carries no
     * audio, so a host that ships none has nothing to play. Set one and every frame
     * pumps it, and so does every touch this view delivers, because a listener
     * fires outside any tick. A host that sends pointer events itself pumps after
     * those. Built for one player: replace it when [player] changes.
     */
    var audio: KinetoAudioDirector? = null
        set(value) {
            if (field !== value) field?.stopAll()
            field = value
        }

    /**
     * Keeps the timeline's soundtrack, the selected clip's and every clip an active
     * state plays, in step with the frame loop. Null by default, like [audio].
     */
    var timelineAudio: KinetoTimelineAudio? = null
        set(value) {
            if (field !== value) field?.pauseAll()
            field = value
        }

    /** What is stopping playback, or null while everything works. Also shown over the surface. */
    var lastError: String? = null
        private set

    private var surfaceHandle: Long = 0

    /** The surface waiting for the GPU, null when none is. */
    private var pendingHolder: SurfaceHolder? = null
    private var failedFrames = 0

    /** Draws one frame. Replaced in tests, which cannot make a driver refuse one. */
    internal var draw: (KinetoPlayer, Long) -> Unit = KinetoPlayer::render
    private var framePosted = false
    private var lastFrameNanos = 0L
    private var pointerDown = false

    private val frameCallback = Choreographer.FrameCallback { frameTimeNanos ->
        framePosted = false
        val currentPlayer = player
        if (!autoplay || currentPlayer == null || surfaceHandle == 0L) {
            lastFrameNanos = 0L
            return@FrameCallback
        }

        if (lastFrameNanos != 0L) {
            val deltaSeconds = ((frameTimeNanos - lastFrameNanos) / 1_000_000_000.0).coerceAtMost(0.05)
            try {
                currentPlayer.advance(deltaSeconds)
            } catch (error: KinetoRuntimeException) {
                // Reposting would hit the same error at 60 Hz. A new player or a
                // new surface starts the loop again.
                stopFrameLoop()
                report(error.message ?: "Kineto advance failed")
                return@FrameCallback
            }
            // After the advance, so a sound is never heard for a transition this
            // frame did not actually take.
            pumpAudio(currentPlayer)
        }

        lastFrameNanos = frameTimeNanos
        // One frame a driver refuses is not the end of the animation. A surface that
        // refuses every frame is: a new one, or a new size, starts the loop again.
        failedFrames = if (renderFrame()) 0 else failedFrames + 1
        if (failedFrames < MAX_FAILED_FRAMES) syncFrameLoop() else stopFrameLoop()
    }

    private val surfaceView = SurfaceView(context).apply {
        holder.addCallback(this@KinetoPlayerView)
    }

    private val statusView = TextView(context).apply {
        gravity = Gravity.CENTER
        text = "Kineto runtime: no player loaded"
    }

    init {
        addView(
            surfaceView,
            LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.MATCH_PARENT),
        )
        addView(
            statusView,
            LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.MATCH_PARENT),
        )
    }

    /** Draws the current frame. Returns whether it reached the surface. */
    fun renderFrame(): Boolean {
        val currentPlayer = player ?: return false
        val currentSurface = surfaceHandle
        if (currentSurface == 0L) return false

        return try {
            draw(currentPlayer, currentSurface)
            report(null)
            onFrame?.invoke()
            true
        } catch (error: KinetoRuntimeException) {
            report(error.message ?: "Kineto render failed")
            false
        }
    }

    /**
     * Touch, in the document's own coordinates. The engine undoes the fit and camera
     * it renders with. View pixels are surface pixels here: the surface fills the view.
     */
    override fun onTouchEvent(event: MotionEvent): Boolean {
        if (player == null) return false
        when (event.actionMasked) {
            MotionEvent.ACTION_DOWN -> {
                pointerDown = true
                deliver(KinetoPlayer.PointerEvent.DOWN, event)
            }
            // A drag drives, and fires Enter/Exit as it crosses a subject's edge.
            MotionEvent.ACTION_MOVE -> if (pointerDown) moved(event)
            MotionEvent.ACTION_UP -> release(event)
            // A cancelled touch is an up to the machine: leaving a pointer-down
            // listener latched would strand the state.
            MotionEvent.ACTION_CANCEL -> release(event)
        }
        return true
    }

    private fun release(event: MotionEvent) {
        if (!pointerDown) return
        pointerDown = false
        deliver(KinetoPlayer.PointerEvent.UP, event)
        // A lifted finger is no longer over anything: end the hover so an Enter
        // effect does not stick. A mouse released over a subject is still over
        // it — the hover events that follow keep tracking it.
        if (event.getToolType(event.actionIndex) != MotionEvent.TOOL_TYPE_MOUSE) {
            deliver(KinetoPlayer.PointerEvent.EXIT, event)
        }
    }

    /**
     * Mouse, trackpad and hovering stylus: a hover is a move with no button down, so
     * Pointer Enter/Exit fire without a press. Leaving the view ends the hover.
     */
    override fun onHoverEvent(event: MotionEvent): Boolean {
        if (player == null) return false
        when (event.actionMasked) {
            MotionEvent.ACTION_HOVER_ENTER, MotionEvent.ACTION_HOVER_MOVE -> moved(event)
            // A press also ends the hover stream (HOVER_EXIT, then DOWN) with a
            // button held; that pointer has not left, so it is not an Exit.
            MotionEvent.ACTION_HOVER_EXIT -> if (!pointerDown && event.buttonState == 0) {
                deliver(KinetoPlayer.PointerEvent.EXIT, event)
            }
        }
        return true
    }

    private fun documentPoint(player: KinetoPlayer, event: MotionEvent) = player.documentPoint(
        width.toDouble(),
        height.toDouble(),
        event.x.toDouble(),
        event.y.toDouble(),
    )

    private fun deliver(kind: KinetoPlayer.PointerEvent, event: MotionEvent) {
        val currentPlayer = player ?: return
        val fired = try {
            val point = documentPoint(currentPlayer, event)
            currentPlayer.pointerEvent(kind, point.x, point.y).also { pumpFired(currentPlayer) }
        } catch (error: KinetoRuntimeException) {
            report(error.message ?: "Kineto pointer event failed")
            0
        }
        onPointerEvent?.invoke(kind, fired)
    }

    private fun moved(event: MotionEvent) {
        val currentPlayer = player ?: return
        try {
            val point = documentPoint(currentPlayer, event)
            currentPlayer.pointerMoved(point.x, point.y)
        } catch (error: KinetoRuntimeException) {
            report(error.message ?: "Kineto pointer move failed")
        }
    }

    private fun pumpFired(player: KinetoPlayer) {
        try {
            audio?.pump(player)
        } catch (error: KinetoRuntimeException) {
            report(error.message ?: "Kineto audio failed")
        }
    }

    private fun pumpAudio(player: KinetoPlayer) {
        pumpFired(player)
        audio?.collectFinished()
        try {
            timelineAudio?.sync(player)
        } catch (error: KinetoRuntimeException) {
            report(error.message ?: "Kineto timeline audio failed")
        }
    }

    /** The machine stops advancing, so its sounds stop too, as on iOS. */
    private fun silenceAudio() {
        audio?.stopAll()
        timelineAudio?.pauseAll()
    }

    private fun report(message: String?) {
        // Every good frame reports null. Setting the text each time would redraw the
        // view hierarchy along with it.
        if (lastError == message && statusView.text.contentEquals(message.orEmpty())) return
        lastError = message
        statusView.text = message.orEmpty()
    }

    override fun surfaceCreated(holder: SurfaceHolder) {
        attachSurface(holder)
    }

    override fun surfaceChanged(
        holder: SurfaceHolder,
        format: Int,
        width: Int,
        height: Int,
    ) {
        if (surfaceHandle == 0L) {
            attachSurface(holder)
            return
        }
        if (width <= 0 || height <= 0) return
        val status = KinetoRuntimeJni.nativeResizeSurface(surfaceHandle, width, height)
        if (status == STATUS_OK) {
            failedFrames = 0
            renderFrame()
            syncFrameLoop()
        } else {
            report(surfaceError(status))
        }
    }

    override fun surfaceDestroyed(holder: SurfaceHolder) {
        destroySurface()
    }

    override fun onDetachedFromWindow() {
        stopFrameLoop()
        silenceAudio()
        super.onDetachedFromWindow()
    }

    /**
     * The first surface in a process sets up the GPU, which takes long enough to
     * freeze the app, so that happens on a worker. The surface may be gone, or be
     * another one, by the time it is done.
     */
    private fun attachSurface(holder: SurfaceHolder) {
        if (pendingHolder === holder) return
        destroySurface()
        pendingHolder = holder
        KinetoGpu.prepare {
            if (pendingHolder === holder) {
                pendingHolder = null
                createSurface(holder)
            }
        }
    }

    private fun createSurface(holder: SurfaceHolder) {
        val width = surfaceView.width.takeIf { it > 0 } ?: holder.surfaceFrame.width()
        val height = surfaceView.height.takeIf { it > 0 } ?: holder.surfaceFrame.height()
        if (width <= 0 || height <= 0) {
            report("Kineto runtime: surface has no size")
            return
        }

        surfaceHandle = KinetoRuntimeJni.nativeAttachSurface(holder.surface, width, height)
        if (surfaceHandle == 0L) {
            report(surfaceError(STATUS_RENDER_FAILED))
            return
        }
        failedFrames = 0
        renderFrame()
        syncFrameLoop()
    }

    private fun destroySurface() {
        pendingHolder = null
        stopFrameLoop()
        val handle = surfaceHandle
        if (handle == 0L) return
        surfaceHandle = 0
        KinetoRuntimeJni.nativeDestroySurface(handle)
    }

    private fun syncFrameLoop() {
        if (!autoplay || player == null || surfaceHandle == 0L) {
            stopFrameLoop()
            return
        }
        if (framePosted) return
        framePosted = true
        Choreographer.getInstance().postFrameCallback(frameCallback)
    }

    private fun stopFrameLoop() {
        // A timeline that is not moving makes no sound; the next frame resumes it.
        timelineAudio?.pauseAll()
        if (framePosted) {
            Choreographer.getInstance().removeFrameCallback(frameCallback)
            framePosted = false
        }
        lastFrameNanos = 0L
    }

    private fun surfaceError(status: Int): String {
        val message = KinetoRuntimeJni.nativeSurfaceLastError()
        return message.ifBlank { "Kineto surface operation failed ($status)" }
    }

    companion object {
        private const val STATUS_OK = 0
        private const val STATUS_RENDER_FAILED = 5

        /** About a second of nothing but failures. */
        private const val MAX_FAILED_FRAMES = 60
    }
}

/** The GPU every view shares, set up once per process. Main thread only. */
private object KinetoGpu {
    private val worker = Executors.newSingleThreadExecutor { task ->
        Thread(task, "kineto-gpu").apply { isDaemon = true }
    }
    private val main = Handler(Looper.getMainLooper())
    private var isReady = false

    /**
     * Calls [done] when the slow part is over, at once when it was before. Creating
     * the surface is what tells whether the GPU will do: some only answer to one.
     */
    fun prepare(done: () -> Unit) {
        if (isReady) {
            done()
            return
        }
        worker.execute {
            val status = KinetoRuntimeJni.nativePrepareGpu()
            main.post {
                if (status == 0) isReady = true
                done()
            }
        }
    }
}

package app.kineto.runtime

import android.content.Context
import android.content.res.AssetFileDescriptor
import android.media.AudioAttributes
import android.media.MediaPlayer
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import java.io.File
import java.io.FileNotFoundException
import java.io.IOException
import java.security.MessageDigest
import java.util.concurrent.ExecutorService
import java.util.concurrent.Executors

// Runtime audio for state-machine sounds and timeline clips: the Android half of
// what `KinetoAudio.swift` does on iOS.
//
// A `.kvk` carries no audio bytes. It names the sounds a machine can fire and the
// files its timeline clips were authored against, and the app ships the files. So
// playback is three pieces: a [KinetoAudioLibrary] that says which file a named
// sound means, a [KinetoAudioDirector] that plays what fired, and a
// [KinetoTimelineAudio] that keeps the timeline's soundtrack in step. The engine
// reports; nothing in Rust makes a noise.

/** Where a sound's file comes from. The app ships it; the `.kvk` only names it. */
sealed class KinetoSoundSource {
    /** A file in the APK's `assets/`, addressed by its path there. */
    data class Asset(val path: String) : KinetoSoundSource()

    /** A raw resource, `R.raw.click`. */
    data class Resource(val resId: Int) : KinetoSoundSource()

    /** A file on disk. */
    data class FilePath(val path: String) : KinetoSoundSource()

    /**
     * Audio bytes held in memory. `extension` is a hint for the decoder (`wav`,
     * `mp3`); the bytes are written to the cache directory once and played from
     * there, because neither MediaPlayer nor SoundPool reads from memory.
     */
    class Bytes(val bytes: ByteArray, val extension: String = "") : KinetoSoundSource()
}

/**
 * One playing sound.
 *
 * An interface rather than `MediaPlayer` directly, for the same reason Swift's
 * `KinetoSound` is a protocol: the director and the timeline can then be exercised
 * in a JVM test with no audio device, which is where every rule below is pinned.
 */
interface KinetoSound {
    fun play()

    /** Stops and releases. A stopped sound is never played again. */
    fun stop()

    /** Linear gain, 0..1. Timeline clips carry an authored volume; one-shots do not. */
    fun setVolume(volume: Double) {}

    /** Moves playback to [positionSeconds] into the file. Only the timeline seeks. */
    fun seek(positionSeconds: Double) {}

    /** Where playback has got to, or null when the implementation cannot say. */
    val currentPosition: Double? get() = null

    /** Whether it has played to the end. Null when the implementation cannot say. */
    val isFinished: Boolean? get() = null

    /** Whether its file turned out not to open, after the sound was handed out. */
    val isFailed: Boolean get() = false
}

/** Makes sounds from sources. */
fun interface KinetoSoundFactory {
    /**
     * A sound for [source], or null when it cannot be opened. A factory that opens
     * files later reports that through [KinetoSound.isFailed]. A file that will not
     * open is not an error the machine should notice.
     */
    fun makeSound(source: KinetoSoundSource): KinetoSound?
}

/**
 * Which file each named sound means.
 *
 * The `.kvk` gives three handles onto a sound: its id, the name the author gave it,
 * and the file it was authored against. Resolution tries them in that order, as on
 * iOS: an id is exact, a name is what a designer says out loud, and the source file
 * name is the last resort for an app that simply ships the same files.
 */
class KinetoAudioLibrary {
    private val byEventId = HashMap<String, KinetoSoundSource>()
    private val byName = HashMap<String, KinetoSoundSource>()
    private val bySourceName = HashMap<String, KinetoSoundSource>()

    /** Binds a file to an event id (or a timeline asset id): the exact form. */
    fun bindEventId(eventId: String, source: KinetoSoundSource) = apply {
        byEventId[eventId] = source
    }

    /** Binds a file to the name the author gave the sound (`ClickSound`). */
    fun bindName(name: String, source: KinetoSoundSource) = apply { byName[name] = source }

    /**
     * Binds a file to the name of the file the sound or clip was authored against
     * (`click.wav`). Timeline clips resolve through this too.
     */
    fun bindSourceName(sourceName: String, source: KinetoSoundSource) = apply {
        bySourceName[sourceName] = source
    }

    /**
     * Binds every event whose source name is a file under [directory] in the APK's
     * assets, the case when the app ships the files the document was authored with.
     * Returns the events it could not place, so a host can log them rather than
     * discover the silence later.
     */
    fun bindMatchingAssets(
        context: Context,
        events: List<KinetoPlayer.AudioEvent>,
        directory: String = "",
    ): List<KinetoPlayer.AudioEvent> {
        val shipped = try {
            context.assets.list(directory)?.toSet().orEmpty()
        } catch (_: IOException) {
            emptySet()
        }
        return bindMatching(events, shipped) { name ->
            KinetoSoundSource.Asset(if (directory.isEmpty()) name else "$directory/$name")
        }
    }

    /**
     * Binds every file under [directory] in the APK's assets by its file name
     * (`click.wav`, which is how timeline clips and recorded source names match)
     * and by that name without its extension (`click`, how an author might have
     * named the sound). The way the iOS reference app matches a picked file.
     * Returns how many files it bound.
     */
    fun bindAssetDirectory(context: Context, directory: String): Int {
        val files = try {
            context.assets.list(directory)?.toList().orEmpty()
        } catch (_: IOException) {
            emptyList()
        }
        return bindFiles(files) { name ->
            KinetoSoundSource.Asset(if (directory.isEmpty()) name else "$directory/$name")
        }
    }

    internal fun bindFiles(files: List<String>, sourceFor: (String) -> KinetoSoundSource): Int {
        for (file in files) {
            val source = sourceFor(file)
            bindSourceName(file, source)
            val stem = file.substringBeforeLast('.', file)
            if (stem.isNotEmpty() && stem !in byName) bindName(stem, source)
        }
        return files.size
    }

    internal fun bindMatching(
        events: List<KinetoPlayer.AudioEvent>,
        shipped: Set<String>,
        sourceFor: (String) -> KinetoSoundSource,
    ): List<KinetoPlayer.AudioEvent> {
        val unresolved = mutableListOf<KinetoPlayer.AudioEvent>()
        for (event in events) {
            val name = event.sourceName
            if (name == null || name !in shipped) {
                unresolved += event
                continue
            }
            bindEventId(event.id, sourceFor(name))
        }
        return unresolved
    }

    /** The file [event] should play, or null when the app ships none. */
    fun sourceFor(event: KinetoPlayer.AudioEvent): KinetoSoundSource? =
        byEventId[event.id]
            ?: byName[event.name]
            ?: event.sourceName?.let { bySourceName[it] }

    /** A timeline clip's file: by asset id when bound, otherwise by its file name. */
    fun sourceFor(clip: KinetoPlayer.ActiveAudioClip): KinetoSoundSource? =
        sourceFor(KinetoPlayer.AudioEvent(clip.assetId, clip.fileName, clip.fileName))

    /** Whether this library can supply the file a document names. */
    fun hasBinding(fileName: String, assetId: String): Boolean =
        sourceFor(KinetoPlayer.AudioEvent(assetId, fileName, fileName)) != null
}

/**
 * Plays the sounds a machine fires.
 *
 * Drive it from the same place that drives the machine: [pump] after `advance` and
 * after every pointer event, because a listener fires outside any tick.
 * [KinetoPlayerView] does both when it is handed one.
 *
 * Rules it keeps, the same as iOS:
 * * One firing is one sound. Nothing is coalesced: the same sound twice is two
 *   overlapping players, which is what a double-tap is.
 * * A sound the app ships no file for is silent and reported through [onMiss],
 *   never an error, because a machine must keep running.
 * * [stopAll] silences everything this director started and nothing else.
 *
 * Main thread only, like the view that drives it.
 */
class KinetoAudioDirector(
    events: List<KinetoPlayer.AudioEvent>,
    var library: KinetoAudioLibrary = KinetoAudioLibrary(),
    private val factory: KinetoSoundFactory,
) {
    /**
     * Builds a director for [player], reading its catalogue, playing through
     * MediaPlayer. What fired before anything could be heard is dropped, not played
     * late.
     */
    constructor(
        context: Context,
        player: KinetoPlayer,
        library: KinetoAudioLibrary = KinetoAudioLibrary(),
    ) : this(
        player.also { it.takeFiredAudioEvents() }.audioEvents(),
        library,
        KinetoMediaPlayerSoundFactory(context),
    )

    /** Why a firing made no sound. */
    sealed class Miss {
        /** The event id is not in the document: a stale reference. */
        data class UnknownEvent(val eventId: String) : Miss()

        /** The document names the sound; the app ships no file for it. */
        data class NoFile(val event: KinetoPlayer.AudioEvent) : Miss()

        /** The file is there but would not open. */
        data class Unplayable(
            val event: KinetoPlayer.AudioEvent,
            val source: KinetoSoundSource,
        ) : Miss()
    }

    /** Every firing that made no sound. Diagnostics, not an error path. */
    var onMiss: ((Miss) -> Unit)? = null

    /**
     * Every firing that was given a sound, so a log shows both halves. A file that
     * then turns out not to open reaches [onMiss] as well, on a later frame.
     */
    var onPlay: ((KinetoPlayer.AudioEvent) -> Unit)? = null

    private val catalogue = events.associateBy { it.id }
    private class Playing(
        val sound: KinetoSound,
        val event: KinetoPlayer.AudioEvent,
        val source: KinetoSoundSource,
    )

    private val playing = mutableListOf<Playing>()

    /** How many sounds this director currently owns. Test and diagnostic seam. */
    val activeSoundCount: Int get() = playing.size

    /** Plays whatever [player] has fired since the last call. Returns how many started. */
    fun pump(player: KinetoPlayer): Int = play(player.takeFiredAudioEvents())

    /** Plays [eventIds] in order: the shape the runtime reports firings in. */
    fun play(eventIds: List<String>): Int {
        var played = 0
        for (id in eventIds) {
            val event = catalogue[id]
            if (event == null) {
                onMiss?.invoke(Miss.UnknownEvent(id))
                continue
            }
            val source = library.sourceFor(event)
            if (source == null) {
                onMiss?.invoke(Miss.NoFile(event))
                continue
            }
            val sound = factory.makeSound(source)
            if (sound == null) {
                onMiss?.invoke(Miss.Unplayable(event, source))
                continue
            }
            playing += Playing(sound, event, source)
            sound.play()
            onPlay?.invoke(event)
            played += 1
        }
        return played
    }

    /**
     * Stops every sound this director started. What a host calls when the machine
     * stops, the document is swapped, or the view goes away.
     */
    fun stopAll() {
        val sounds = playing.toList()
        playing.clear()
        sounds.forEach { it.sound.stop() }
    }

    /**
     * Releases finished sounds, so a long session does not accumulate players. A
     * sound that cannot say whether it finished is left to [stopAll]. Reports the
     * ones whose file did not open.
     */
    fun collectFinished() {
        val done = playing.filter { it.sound.isFinished == true || it.sound.isFailed }
        if (done.isEmpty()) return
        playing.removeAll(done)
        for (it in done) {
            it.sound.stop()
            if (it.sound.isFailed) onMiss?.invoke(Miss.Unplayable(it.event, it.source))
        }
    }
}

/**
 * Keeps the timeline's soundtrack in step with the playhead.
 *
 * The director plays one-shots. A timeline clip is continuous: it has a position,
 * and the runtime says every frame what should be sounding and where
 * ([KinetoPlayer.activeAudioClips], which includes the clips active states play).
 * So this converges rather than triggers: start what appeared, stop what
 * disappeared, re-seek what jumped. The same contract as iOS's
 * `KinetoTimelineAudio` and the editor's `AudioPlaybackCoordinator`.
 */
class KinetoTimelineAudio(
    var library: KinetoAudioLibrary = KinetoAudioLibrary(),
    private val factory: KinetoSoundFactory,
) {
    constructor(
        context: Context,
        library: KinetoAudioLibrary = KinetoAudioLibrary(),
    ) : this(library, KinetoMediaPlayerSoundFactory(context))

    /**
     * How far a voice may drift from the runtime's position before it is seeked
     * back. Set to catch a jump (a loop, a scrub), not clock drift: re-seeking on
     * drift clicks, periodically and forever.
     */
    var driftTolerance: Double = 0.75

    /**
     * Whether the timeline may make sound at all. [stopAll] clears it so a stop
     * sticks: otherwise the next [sync] starts the same clip again.
     */
    var isEnabled: Boolean = true

    var onMissingFile: ((KinetoPlayer.ActiveAudioClip) -> Unit)? = null
    var onStart: ((KinetoPlayer.ActiveAudioClip) -> Unit)? = null
    var onStop: ((String) -> Unit)? = null

    private val voices = LinkedHashMap<String, KinetoSound>()

    /** Where each clip was on the last [sync]. */
    private val positions = HashMap<String, Double>()

    /** Clips whose file did not open: reported once, not opened again every frame. */
    private val failed = HashSet<String>()

    /** Track ids currently sounding. Test and diagnostic seam. */
    val activeTrackIds: Set<String> get() = voices.keys.toSet()

    /** Polls [player] and converges onto its answer. Call after each `advance`. */
    fun sync(player: KinetoPlayer) = sync(player.activeAudioClips())

    /** Brings playback in line with [clips], the runtime's answer for this frame. */
    fun sync(clips: List<KinetoPlayer.ActiveAudioClip>) {
        if (!isEnabled) {
            silence()
            return
        }
        val wanted = clips.associateBy { it.trackId }

        val gone = voices.keys.filter { it !in wanted }
        for (trackId in gone) {
            voices.remove(trackId)?.stop()
            onStop?.invoke(trackId)
        }

        failed.retainAll(wanted.keys)

        for (clip in clips) {
            if (clip.trackId in failed) continue
            if (voices[clip.trackId]?.isFailed == true) {
                voices.remove(clip.trackId)?.stop()
                failed += clip.trackId
                onMissingFile?.invoke(clip)
                continue
            }
            val voice = voices[clip.trackId]
            val previous = positions.put(clip.trackId, clip.sourcePosition)
            if (voice != null) {
                voice.setVolume(clip.volume)
                val position = voice.currentPosition
                // A loop shorter than the tolerance never drifts past it, so the
                // clip's own step back counts as a jump too.
                val rewound = previous != null && clip.sourcePosition < previous - REWIND
                if (position != null &&
                    (rewound || kotlin.math.abs(position - clip.sourcePosition) > driftTolerance)
                ) {
                    voice.seek(clip.sourcePosition)
                    voice.play()
                }
                continue
            }
            val source = library.sourceFor(clip)
            val made = source?.let(factory::makeSound)
            if (made == null) {
                onMissingFile?.invoke(clip)
                continue
            }
            made.setVolume(clip.volume)
            made.seek(clip.sourcePosition)
            made.play()
            voices[clip.trackId] = made
            onStart?.invoke(clip)
        }
    }

    /** Stops every clip and keeps it stopped until [isEnabled] is set again. */
    fun stopAll() {
        isEnabled = false
        silence()
    }

    /** Stops every clip without touching [isEnabled]: pause, or the view going away. */
    fun pauseAll() = silence()

    private fun silence() {
        val all = voices.values.toList()
        voices.clear()
        failed.clear()
        all.forEach { it.stop() }
    }

    private companion object {
        /**
         * How far back a clip must move to count as a jump: more than one frame of
         * a timeline playing in reverse, less than any loop worth hearing.
         */
        const val REWIND = 0.1
    }
}

/**
 * The real factory: one [MediaPlayer] per sound, the way iOS opens one
 * `AVAudioPlayer` per firing. MediaPlayer rather than SoundPool because the
 * timeline needs seek and a position.
 *
 * Opening a file takes long enough to drop frames, so that happens on a worker.
 * The sound is handed out at once and remembers what it was asked to do until its
 * file is open. One that will not open says so through [KinetoSound.isFailed].
 */
class KinetoMediaPlayerSoundFactory(context: Context) : KinetoSoundFactory {
    private val context = context.applicationContext

    override fun makeSound(source: KinetoSoundSource): KinetoSound =
        OpeningSound(
            open = { open(source) },
            worker = { opener.execute(it) },
            main = { main.post(it) },
            clock = { SystemClock.uptimeMillis() / 1000.0 },
        )

    /** Slow: a decoder is made and the file is read. Null when it cannot be played. */
    private fun open(source: KinetoSoundSource): KinetoSound? {
        val player = MediaPlayer()
        return try {
            player.setAudioAttributes(
                AudioAttributes.Builder()
                    .setUsage(AudioAttributes.USAGE_MEDIA)
                    .setContentType(AudioAttributes.CONTENT_TYPE_SONIFICATION)
                    .build(),
            )
            setDataSource(player, source)
            player.prepare()
            MediaPlayerSound(player)
        } catch (_: IOException) {
            player.release()
            null
        } catch (_: RuntimeException) {
            // A bad state, argument, permission or resource id: no sound either way.
            player.release()
            null
        }
    }

    private fun setDataSource(player: MediaPlayer, source: KinetoSoundSource) {
        when (source) {
            is KinetoSoundSource.Asset -> try {
                context.assets.openFd(source.path).use { player.setDataSource(it) }
            } catch (_: FileNotFoundException) {
                // A compressed asset has no file descriptor of its own.
                player.setDataSource(cached("asset-${source.path}", source.path) {
                    context.assets.open(source.path).use { it.readBytes() }
                }.path)
            }
            is KinetoSoundSource.Resource ->
                context.resources.openRawResourceFd(source.resId).use { player.setDataSource(it) }
            is KinetoSoundSource.FilePath -> player.setDataSource(source.path)
            is KinetoSoundSource.Bytes -> player.setDataSource(
                cached(digest(source.bytes), "sound.${source.extension}") { source.bytes }.path,
            )
        }
    }

    private fun MediaPlayer.setDataSource(fd: AssetFileDescriptor) =
        setDataSource(fd.fileDescriptor, fd.startOffset, fd.length)

    /** Writes bytes to the cache once per key and reuses the file after. */
    private fun cached(key: String, nameHint: String, bytes: () -> ByteArray): File {
        val extension = nameHint.substringAfterLast('.', "").takeIf { it.isNotEmpty() }
        val name = digest(key.toByteArray()) + (extension?.let { ".$it" } ?: "")
        val directory = File(context.cacheDir, "kineto-sounds").apply { mkdirs() }
        val file = File(directory, name)
        // Two sounds can open the same file at once on different workers.
        synchronized(cacheLock) {
            if (!file.isFile) {
                val partial = File(directory, "$name.part")
                partial.writeBytes(bytes())
                if (!partial.renameTo(file)) throw IOException("cannot write $file")
            }
        }
        return file
    }

    private fun digest(bytes: ByteArray): String =
        MessageDigest.getInstance("SHA-1").digest(bytes).joinToString("") { "%02x".format(it) }

    private companion object {
        val main = Handler(Looper.getMainLooper())
        val cacheLock = Any()

        /** Two, so one slow file does not hold up every other sound. */
        val opener: ExecutorService = Executors.newFixedThreadPool(2) { task ->
            Thread(task, "kineto-sound").apply { isDaemon = true }
        }
    }
}

/**
 * A sound whose file is still being opened. Calls made meanwhile are kept, and
 * carried out when it is open. Used on the main thread only; [open] runs through
 * [worker], and its result comes back through [main].
 */
internal class OpeningSound(
    open: () -> KinetoSound?,
    worker: (() -> Unit) -> Unit,
    main: (() -> Unit) -> Unit,
    private val clock: () -> Double,
) : KinetoSound {
    private var opened: KinetoSound? = null
    private var stopped = false
    private var volume: Double? = null
    private var position: Double? = null
    private var playingSince: Double? = null

    override var isFailed = false
        private set

    init {
        worker {
            val sound = open()
            main { ready(sound) }
        }
    }

    private fun ready(sound: KinetoSound?) {
        if (stopped) {
            sound?.stop()
            return
        }
        if (sound == null) {
            isFailed = true
            return
        }
        opened = sound
        volume?.let(sound::setVolume)
        val since = playingSince
        // The timeline went on while the file was being opened; a one-shot, which
        // never seeks, starts at its beginning.
        position?.let { sound.seek(it + if (since == null) 0.0 else clock() - since) }
        if (since != null) sound.play()
    }

    override fun play() {
        if (stopped) return
        opened?.play() ?: run { if (playingSince == null) playingSince = clock() }
    }

    override fun stop() {
        if (stopped) return
        stopped = true
        opened?.stop()
    }

    override fun setVolume(volume: Double) {
        this.volume = volume
        opened?.setVolume(volume)
    }

    override fun seek(positionSeconds: Double) {
        opened?.let { return it.seek(positionSeconds) }
        position = positionSeconds
        if (playingSince != null) playingSince = clock()
    }

    override val currentPosition: Double? get() = opened?.currentPosition

    override val isFinished: Boolean get() = stopped || opened?.isFinished == true
}

private class MediaPlayerSound(private val player: MediaPlayer) : KinetoSound {
    private var released = false
    private var finished = false

    init {
        player.setOnCompletionListener { finished = true }
    }

    override fun play() {
        if (released) return
        finished = false
        player.start()
    }

    override fun stop() {
        if (released) return
        released = true
        try {
            player.stop()
        } catch (_: IllegalStateException) {
            // Already stopped or never started: release regardless.
        }
        player.release()
    }

    override fun setVolume(volume: Double) {
        if (released) return
        val gain = volume.coerceIn(0.0, 1.0).toFloat()
        player.setVolume(gain, gain)
    }

    override fun seek(positionSeconds: Double) {
        if (released) return
        player.seekTo((positionSeconds.coerceAtLeast(0.0) * 1000).toInt())
    }

    override val currentPosition: Double?
        get() = if (released) null else player.currentPosition / 1000.0

    override val isFinished: Boolean
        get() = released || finished
}

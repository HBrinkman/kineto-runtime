package app.kineto.runtime

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * The audio rules, pinned without an audio device: the same cases
 * `KinetoAudioTests.swift` pins for iOS.
 */
class KinetoAudioTest {
    private val click = KinetoPlayer.AudioEvent("event-click", "ClickSound", "click.wav")
    private val pop = KinetoPlayer.AudioEvent("event-pop", "PopSound", null)
    private val clickFile = KinetoSoundSource.FilePath("/sounds/click.wav")
    private val popFile = KinetoSoundSource.FilePath("/sounds/pop.wav")

    private class FakeSound(val source: KinetoSoundSource) : KinetoSound {
        var plays = 0
        var stops = 0
        var volume: Double? = null
        var seeks = mutableListOf<Double>()
        var position: Double? = null
        var finished: Boolean? = null

        override fun play() {
            plays += 1
        }

        override fun stop() {
            stops += 1
        }

        override fun setVolume(volume: Double) {
            this.volume = volume
        }

        override fun seek(positionSeconds: Double) {
            seeks += positionSeconds
            position = positionSeconds
        }

        override val currentPosition: Double? get() = position
        override val isFinished: Boolean? get() = finished
    }

    private class FakeFactory(private val unplayable: Set<KinetoSoundSource> = emptySet()) :
        KinetoSoundFactory {
        val made = mutableListOf<FakeSound>()

        override fun makeSound(source: KinetoSoundSource): KinetoSound? {
            if (source in unplayable) return null
            return FakeSound(source).also { made += it }
        }
    }

    // ── Library ────────────────────────────────────────────────────────────────

    @Test
    fun `resolves by id, then name, then source file name`() {
        val byId = KinetoSoundSource.FilePath("/id.wav")
        val byName = KinetoSoundSource.FilePath("/name.wav")
        val bySource = KinetoSoundSource.FilePath("/source.wav")

        val library = KinetoAudioLibrary().bindSourceName("click.wav", bySource)
        assertEquals(bySource, library.sourceFor(click))
        library.bindName("ClickSound", byName)
        assertEquals(byName, library.sourceFor(click))
        library.bindEventId("event-click", byId)
        assertEquals(byId, library.sourceFor(click))

        assertNull(library.sourceFor(pop))
    }

    @Test
    fun `a timeline clip resolves by asset id or by its file name`() {
        val clip = KinetoPlayer.ActiveAudioClip("track-1", "asset-1", "success.wav", 0.0, 1.0)
        val library = KinetoAudioLibrary()
        assertTrue(!library.hasBinding("success.wav", "asset-1"))

        library.bindSourceName("success.wav", clickFile)
        assertEquals(clickFile, library.sourceFor(clip))

        library.bindEventId("asset-1", popFile)
        assertEquals(popFile, library.sourceFor(clip))
    }

    @Test
    fun `binding a directory matches file names and their stems`() {
        val library = KinetoAudioLibrary()
        val bound = library.bindFiles(listOf("click.wav", "PopSound.mp3")) {
            KinetoSoundSource.Asset("sounds/$it")
        }

        assertEquals(2, bound)
        assertEquals(KinetoSoundSource.Asset("sounds/click.wav"), library.sourceFor(click))
        assertEquals(KinetoSoundSource.Asset("sounds/PopSound.mp3"), library.sourceFor(pop))
    }

    @Test
    fun `matching by source name reports what it could not place`() {
        val library = KinetoAudioLibrary()
        val unresolved = library.bindMatching(listOf(click, pop), setOf("click.wav")) {
            KinetoSoundSource.Asset(it)
        }

        assertEquals(listOf(pop), unresolved)
        assertEquals(KinetoSoundSource.Asset("click.wav"), library.sourceFor(click))
    }

    // ── Director ───────────────────────────────────────────────────────────────

    @Test
    fun `one firing is one sound and a double tap overlaps`() {
        val factory = FakeFactory()
        val library = KinetoAudioLibrary().bindEventId("event-click", clickFile)
        val director = KinetoAudioDirector(listOf(click, pop), library, factory)
        val played = mutableListOf<String>()
        director.onPlay = { played += it.id }

        assertEquals(2, director.play(listOf("event-click", "event-click")))

        assertEquals(2, factory.made.size)
        assertTrue(factory.made.all { it.plays == 1 })
        assertEquals(2, director.activeSoundCount)
        assertEquals(listOf("event-click", "event-click"), played)
    }

    @Test
    fun `a missing or unknown sound is silent and reported`() {
        val factory = FakeFactory(unplayable = setOf(popFile))
        val library = KinetoAudioLibrary().bindEventId("event-pop", popFile)
        val director = KinetoAudioDirector(listOf(click, pop), library, factory)
        val misses = mutableListOf<KinetoAudioDirector.Miss>()
        director.onMiss = { misses += it }

        assertEquals(0, director.play(listOf("event-click", "event-pop", "event-gone")))

        assertEquals(
            listOf(
                KinetoAudioDirector.Miss.NoFile(click),
                KinetoAudioDirector.Miss.Unplayable(pop, popFile),
                KinetoAudioDirector.Miss.UnknownEvent("event-gone"),
            ),
            misses,
        )
        assertEquals(0, director.activeSoundCount)
    }

    @Test
    fun `stopAll stops everything it started and collectFinished releases the finished`() {
        val factory = FakeFactory()
        val library = KinetoAudioLibrary().bindEventId("event-click", clickFile)
        val director = KinetoAudioDirector(listOf(click), library, factory)
        director.play(listOf("event-click", "event-click", "event-click"))

        factory.made[0].finished = true
        factory.made[1].finished = null // cannot tell: left to stopAll
        director.collectFinished()
        assertEquals(2, director.activeSoundCount)
        assertEquals(1, factory.made[0].stops)

        director.stopAll()
        assertEquals(0, director.activeSoundCount)
        assertTrue(factory.made.all { it.stops == 1 })
    }

    // ── Timeline ───────────────────────────────────────────────────────────────

    private fun clip(track: String, position: Double, volume: Double = 1.0) =
        KinetoPlayer.ActiveAudioClip(track, "asset-$track", "$track.wav", position, volume)

    private fun timeline(factory: FakeFactory) = KinetoTimelineAudio(
        KinetoAudioLibrary()
            .bindSourceName("a.wav", clickFile)
            .bindSourceName("b.wav", popFile),
        factory,
    )

    @Test
    fun `the timeline starts at the runtime's position and volume`() {
        val factory = FakeFactory()
        val timeline = timeline(factory)

        timeline.sync(listOf(clip("a", 0.5, volume = 0.8)))

        val voice = factory.made.single()
        assertEquals(listOf(0.5), voice.seeks)
        assertEquals(0.8, voice.volume!!, 1e-9)
        assertEquals(1, voice.plays)
        assertEquals(setOf("a"), timeline.activeTrackIds)
    }

    @Test
    fun `the timeline converges and only re-seeks on a jump`() {
        val factory = FakeFactory()
        val timeline = timeline(factory)
        val stopped = mutableListOf<String>()
        timeline.onStop = { stopped += it }
        timeline.sync(listOf(clip("a", 0.0)))
        val voice = factory.made.single()

        // Small drift: left alone, because re-seeking clicks.
        voice.position = 0.3
        timeline.sync(listOf(clip("a", 0.5, volume = 0.4)))
        assertEquals(listOf(0.0), voice.seeks)
        assertEquals(0.4, voice.volume!!, 1e-9)

        // A loop wrapped: a jump, so it seeks and keeps playing.
        timeline.sync(listOf(clip("a", 2.0)))
        assertEquals(listOf(0.0, 2.0), voice.seeks)
        assertEquals(2, voice.plays)

        // Another clip appears, the first one goes.
        timeline.sync(listOf(clip("b", 0.1)))
        assertEquals(1, voice.stops)
        assertEquals(listOf("a"), stopped)
        assertEquals(setOf("b"), timeline.activeTrackIds)
    }

    @Test
    fun `a loop shorter than the drift tolerance restarts, reverse play does not`() {
        val factory = FakeFactory()
        val timeline = timeline(factory)
        timeline.sync(listOf(clip("a", 0.0)))
        timeline.sync(listOf(clip("a", 0.48)))
        val voice = factory.made.single()
        voice.position = 0.5

        timeline.sync(listOf(clip("a", 0.44)))
        assertEquals(listOf(0.0), voice.seeks)

        timeline.sync(listOf(clip("a", 0.01)))
        assertEquals(listOf(0.0, 0.01), voice.seeks)
        assertEquals(2, voice.plays)
    }

    @Test
    fun `a stop sticks while a pause resumes on the next sync`() {
        val factory = FakeFactory()
        val timeline = timeline(factory)
        val missing = mutableListOf<String>()
        timeline.onMissingFile = { missing += it.trackId }

        timeline.sync(listOf(clip("a", 0.0), clip("c", 0.0)))
        assertEquals(listOf("c"), missing)

        timeline.pauseAll()
        assertTrue(timeline.activeTrackIds.isEmpty())
        timeline.sync(listOf(clip("a", 0.1)))
        assertEquals(setOf("a"), timeline.activeTrackIds)

        timeline.stopAll()
        timeline.sync(listOf(clip("a", 0.2)))
        assertTrue(timeline.activeTrackIds.isEmpty())

        timeline.isEnabled = true
        timeline.sync(listOf(clip("a", 0.3)))
        assertEquals(setOf("a"), timeline.activeTrackIds)
    }

    // ── Opening off the main thread ────────────────────────────────────────────

    /** Files open when the test says so, and time is what it says. */
    private inner class SlowFactory : KinetoSoundFactory {
        val opening = mutableListOf<() -> Unit>()
        val made = mutableListOf<FakeSound>()
        var opens = true
        var now = 0.0

        override fun makeSound(source: KinetoSoundSource): KinetoSound = OpeningSound(
            open = { if (opens) FakeSound(source).also { made += it } else null },
            worker = { opening += it },
            main = { it() },
            clock = { now },
        )

        fun finishOpening() = opening.toList().also { opening.clear() }.forEach { it() }
    }

    @Test
    fun `a firing returns before its file is open and is heard after`() {
        val slow = SlowFactory()
        val director = KinetoAudioDirector(
            listOf(click), KinetoAudioLibrary().bindEventId(click.id, clickFile), slow,
        )
        assertEquals(1, director.play(listOf(click.id)))
        director.collectFinished()
        assertEquals(1, director.activeSoundCount)
        assertTrue(slow.made.isEmpty())

        slow.now = 0.3
        slow.finishOpening()
        assertEquals(1, slow.made.single().plays)
        assertTrue("a one-shot starts at its beginning", slow.made.single().seeks.isEmpty())
    }

    @Test
    fun `a sound stopped while its file opens is never heard`() {
        val slow = SlowFactory()
        val director = KinetoAudioDirector(
            listOf(click), KinetoAudioLibrary().bindEventId(click.id, clickFile), slow,
        )
        director.play(listOf(click.id))
        director.stopAll()
        slow.finishOpening()
        assertEquals(0, slow.made.single().plays)
        assertEquals("the opened file is released", 1, slow.made.single().stops)
    }

    @Test
    fun `a file that does not open is reported once`() {
        val slow = SlowFactory().apply { opens = false }
        val misses = mutableListOf<KinetoAudioDirector.Miss>()
        val director = KinetoAudioDirector(
            listOf(click), KinetoAudioLibrary().bindEventId(click.id, clickFile), slow,
        ).apply { onMiss = { misses += it } }
        director.play(listOf(click.id))
        slow.finishOpening()
        repeat(3) { director.collectFinished() }
        assertEquals(listOf(KinetoAudioDirector.Miss.Unplayable(click, clickFile)), misses)
        assertEquals(0, director.activeSoundCount)
    }

    @Test
    fun `a timeline clip joins where the playhead is once its file is open`() {
        val slow = SlowFactory()
        val timeline = KinetoTimelineAudio(
            KinetoAudioLibrary().bindSourceName("song.wav", clickFile), slow,
        )
        fun clip(at: Double) = KinetoPlayer.ActiveAudioClip("track", "asset", "song.wav", at, 0.5)
        timeline.sync(listOf(clip(2.0)))
        slow.now = 0.25
        timeline.sync(listOf(clip(2.25)))
        assertEquals(1, slow.opening.size)
        slow.finishOpening()
        val sound = slow.made.single()
        assertEquals(listOf(2.25), sound.seeks)
        assertEquals(0.5, sound.volume!!, 0.0)
        assertEquals(1, sound.plays)
    }

    @Test
    fun `a timeline clip whose file does not open is not tried every frame`() {
        val slow = SlowFactory().apply { opens = false }
        var missing = 0
        val timeline = KinetoTimelineAudio(
            KinetoAudioLibrary().bindSourceName("song.wav", clickFile), slow,
        ).apply { onMissingFile = { missing += 1 } }
        val clip = KinetoPlayer.ActiveAudioClip("track", "asset", "song.wav", 0.0, 1.0)
        timeline.sync(listOf(clip))
        slow.finishOpening()
        repeat(5) { timeline.sync(listOf(clip)) }
        assertEquals(1, missing)
        assertTrue(slow.opening.isEmpty())
    }
}

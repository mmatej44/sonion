//! Coordinates piece download state by wrapping ChunkTracker with inflight piece tracking.
//!
//! This module provides the [`PieceTracker`] type which encapsulates the relationship between
//! queued pieces (in ChunkTracker) and in-flight pieces (being downloaded).
//!
//! The key invariant maintained is: a piece is in exactly one state at any time:
//! - HAVE (completed)
//! - QUEUED (available to download)
//! - IN_FLIGHT (currently being downloaded)
//! - NOT_NEEDED (not selected for download)
//!
//! Changed for sonion: peers are asked for a few chunks at a time instead of whole pieces, and
//! what to ask for next is decided anew each time. What a stream is about to read comes from all
//! peers together, in the order it is read, so on a slow line the bandwidth goes to the bytes that
//! somebody waits for. Every other piece still comes from a single peer.

use std::{
    collections::{HashMap, HashSet},
    ops::Range,
    time::{Duration, Instant},
};

use buffers::ByteBuf;
use librqbit_core::{
    constants::CHUNK_SIZE,
    lengths::{ChunkInfo, ValidPieceIndex},
};
use peer_binary_protocol::Piece;

use crate::{
    chunk_tracker::{ChunkMarkingResult, ChunkTracker},
    file_info::FileInfo,
    type_aliases::{BS, FileInfos, FilePriorities, PeerHandle},
};

/// How many chunks a peer is asked for before it is decided anew what matters most.
const BATCH: usize = 4;
/// How many peers may be asked for the same chunk at the same time.
const MAX_COPIES: usize = 3;
/// Only this close to where a stream reads, a chunk that takes too long is asked for once more.
const HURRY: u64 = 1024 * 1024;
/// When nothing has arrived of a piece for this long, another peer may take it.
const STALLED: Duration = Duration::from_secs(8);

/// How many chunks arrived lately. The older they are the less they count, so that it is also
/// about how many arrive in a second.
#[derive(Debug, Clone, Copy)]
pub struct Flow {
    level: f64,
    at: Instant,
}

impl Flow {
    pub fn new(now: Instant) -> Self {
        Self {
            level: 0.0,
            at: now,
        }
    }

    pub fn add(&mut self, now: Instant) {
        self.level = self.level(now) + 1.0;
        self.at = now;
    }

    pub fn level(&self, now: Instant) -> f64 {
        let age = now.saturating_duration_since(self.at).as_secs_f64();
        self.level * (-age).exp()
    }
}

#[derive(Debug, Clone, Copy)]
struct Ask {
    peer: PeerHandle,
    at: Instant,
}

#[derive(Debug, Default)]
struct ChunkState {
    /// Who was asked for it and has not answered yet.
    asked: Vec<Ask>,
    /// It is being written to the disk right now.
    is_writing: bool,
    /// Whose data is on the disk.
    sender: Option<PeerHandle>,
}

impl ChunkState {
    fn is_open(&self) -> bool {
        !self.is_writing && self.asked.is_empty()
    }

    /// Whether `peer` should be asked as well, because the others take too long.
    fn is_late(&self, peer: PeerHandle, patience: Duration, now: Instant) -> bool {
        !self.is_writing
            && self.asked.len() < MAX_COPIES
            && self.asked.iter().all(|ask| ask.peer != peer)
            && self
                .asked
                .last()
                .is_some_and(|ask| now.saturating_duration_since(ask.at) > patience)
    }
}

/// Tracks a piece currently being downloaded.
#[derive(Debug)]
struct InflightPiece {
    /// The peer that gets all of it, as long as no stream is about to read it. Nobody if it was
    /// begun for a stream, or if that peer is gone.
    owner: Option<PeerHandle>,
    started: Instant,
    /// When something of it arrived last.
    progress: Instant,
    chunks: Vec<ChunkState>,
    /// No chunk before this one is open.
    cursor: usize,
}

impl InflightPiece {
    fn new(chunks: usize, now: Instant) -> Self {
        Self {
            owner: None,
            started: now,
            progress: now,
            chunks: std::iter::repeat_with(ChunkState::default)
                .take(chunks)
                .collect(),
            cursor: 0,
        }
    }

    fn first_open(&self, downloaded: &BS) -> Option<usize> {
        (self.cursor..self.chunks.len())
            .find(|index| !downloaded[*index] && self.chunks[*index].is_open())
    }

    /// Whether there is anything left that a peer could send.
    fn is_missing_something(&self, downloaded: &BS) -> bool {
        self.chunks
            .iter()
            .enumerate()
            .any(|(index, chunk)| !downloaded[index] && !chunk.is_writing)
    }
}

/// Parameters for acquiring chunks.
pub struct AcquireRequest<'a, P>
where
    P: Fn(ValidPieceIndex) -> bool,
{
    /// The peer requesting something to do.
    pub peer: PeerHandle,
    /// The peer's average piece download time (for steal calculations).
    pub peer_avg_time: Option<Duration>,
    /// How many chunks the peer may be asked for right now.
    pub room: usize,
    /// How long the peer is going to take, once that is known.
    pub expected: Option<Duration>,
    /// What streams are about to read, as places in the torrent.
    pub windows: &'a [Range<u64>],
    /// File download priority ordering.
    pub file_priorities: &'a FilePriorities,
    /// File metadata for iterating pieces.
    pub file_infos: &'a FileInfos,
    /// Returns true if the peer has the given piece.
    pub peer_has_piece: P,
}

/// What to ask a peer for.
#[derive(Debug, Default)]
pub struct Acquired {
    /// Parts of a single piece. Empty if there is nothing to do for the peer.
    pub chunks: Vec<ChunkInfo>,
    /// Peers that were too slow with this piece. The caller MUST call `peers.on_steal()` for each
    /// of them, so that they stop sending it.
    pub taken_from: Vec<(PeerHandle, ValidPieceIndex)>,
}

/// A piece of which everything has arrived.
#[derive(Debug)]
pub struct Finished {
    pub elapsed: Duration,
    /// The peer that got the piece to itself, if there was one.
    pub owner: Option<PeerHandle>,
    /// Who sent each chunk. Nobody, if it was there from last time.
    pub senders: Vec<Option<PeerHandle>>,
}

/// Who sent each chunk of a piece, with a digest of what it was.
pub type Attempt = Vec<(Option<PeerHandle>, u64)>;

/// A chunk that a stream should get next.
struct Place {
    piece: ValidPieceIndex,
    chunks: Range<usize>,
    /// How far it is from where the stream reads.
    ahead: u64,
    /// Others were asked for it already, longer than this ago.
    late: Option<Duration>,
}

/// Coordinates piece download state.
///
/// Wraps a [`ChunkTracker`] with tracking of which pieces are currently being downloaded
/// (in-flight), and of whom each chunk was asked. This ensures that:
///
/// - A chunk is only asked of one peer at a time, unless a stream waits for it for too long
/// - What a peer was asked for is open to others when it dies or chokes us
/// - State transitions maintain invariants
pub struct PieceTracker {
    chunks: ChunkTracker,
    inflight: HashMap<ValidPieceIndex, InflightPiece>,
    /// Pieces of several peers that failed their check, to find out who sent garbage once the
    /// right data is there.
    suspects: HashMap<ValidPieceIndex, Attempt>,
    /// What arrives from all peers together.
    flow: Flow,
    /// How long chunks usually take, in seconds.
    latency: Option<f64>,
}

impl PieceTracker {
    // === CONSTRUCTION ===

    /// Create a new PieceTracker wrapping the given ChunkTracker.
    pub fn new(chunks: ChunkTracker) -> Self {
        Self {
            chunks,
            inflight: HashMap::new(),
            suspects: HashMap::new(),
            flow: Flow::new(Instant::now()),
            latency: None,
        }
    }

    /// Read-only access to the underlying ChunkTracker.
    pub fn chunks(&self) -> &ChunkTracker {
        &self.chunks
    }

    /// Consume the PieceTracker, requeuing any in-flight pieces.
    ///
    /// This is used when pausing a torrent - any pieces that were being downloaded
    /// need to be put back in the queue so they can be completed on resume.
    pub fn into_chunks(mut self) -> ChunkTracker {
        self.chunks.requeue(self.inflight.into_keys());
        self.chunks
    }

    // === ACQUISITION ===

    /// Finds something to ask a peer for.
    ///
    /// The strategy is:
    /// 1. What a stream reads next, together with all other peers
    /// 2. The rest of the piece the peer has begun
    /// 3. A piece from a peer that's 10x slower
    /// 4. A piece that somebody left unfinished, or one from the queue
    /// 5. A piece from a peer that's 3x slower, or that nothing arrives of any more
    pub fn acquire<P>(&mut self, req: &AcquireRequest<'_, P>) -> Acquired
    where
        P: Fn(ValidPieceIndex) -> bool,
    {
        self.acquire_at(req, Instant::now())
    }

    fn acquire_at<P>(&mut self, req: &AcquireRequest<'_, P>, now: Instant) -> Acquired
    where
        P: Fn(ValidPieceIndex) -> bool,
    {
        let room = req.room.min(BATCH);
        if room == 0 {
            return Acquired::default();
        }

        if let Some(place) = self.next_for_streams(req, now) {
            return Acquired {
                chunks: self.ask(req.peer, &place, room, now),
                taken_from: Vec::new(),
            };
        }

        if let Some(own) = self.first_open(req, |piece| piece.owner == Some(req.peer)) {
            return self.go_on_with(own, req.peer, room, now);
        }
        if let Some(stolen) = self.try_steal(req, 10.0, room, now) {
            return stolen;
        }
        if let Some(orphan) = self.first_open(req, |piece| piece.owner.is_none()) {
            return self.go_on_with(orphan, req.peer, room, now);
        }
        if let Some(piece) = self.next_queued(req) {
            return self.go_on_with(piece, req.peer, room, now);
        }
        if let Some(stolen) = self.try_steal(req, 3.0, room, now) {
            return stolen;
        }
        let stalled = self.slowest(req, |piece| {
            now.saturating_duration_since(piece.progress) > STALLED
        });
        stalled.map_or_else(Acquired::default, |piece| {
            self.take_over(piece, req.peer, room, now)
        })
    }

    /// The missing chunk that is closest to where its stream reads.
    fn next_for_streams<P>(&self, req: &AcquireRequest<'_, P>, now: Instant) -> Option<Place>
    where
        P: Fn(ValidPieceIndex) -> bool,
    {
        let lead = self.lead(req.expected, now);
        req.windows
            .iter()
            .filter_map(|window| {
                // A slow peer gets something that is only needed by the time it arrives.
                let skip = lead.min((window.end - window.start) / 2);
                let later = (skip > 0)
                    .then(|| self.next_in_window(req, window, skip, false, now))
                    .flatten();
                later.or_else(|| self.next_in_window(req, window, 0, lead == 0, now))
            })
            .min_by_key(|place| place.ahead)
    }

    /// How many bytes the others fetch until a peer that is slower than usual has answered.
    fn lead(&self, expected: Option<Duration>, now: Instant) -> u64 {
        let usual = 2.0 * self.latency.unwrap_or_default().max(0.5);
        let extra = expected.map_or(0.0, |expected| expected.as_secs_f64() - usual);
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let bytes = (extra.max(0.0) * self.flow.level(now) * f64::from(CHUNK_SIZE)) as u64;
        bytes
    }

    /// How long a chunk may take before another peer is asked for it too. That is worth it sooner
    /// if the other one is fast.
    fn patience(&self, expected: Option<Duration>) -> Duration {
        let usual = 2.5 * self.latency.unwrap_or(0.8);
        let seconds = expected.map_or(usual, |expected| usual.min(2.0 * expected.as_secs_f64()));
        Duration::from_secs_f64(seconds.clamp(0.5, 6.0))
    }

    fn next_in_window<P>(
        &self,
        req: &AcquireRequest<'_, P>,
        window: &Range<u64>,
        skip: u64,
        takes_late: bool,
        now: Instant,
    ) -> Option<Place>
    where
        P: Fn(ValidPieceIndex) -> bool,
    {
        let lengths = self.chunks.get_lengths();
        let patience = self.patience(req.expected);
        let chunk_size = u64::from(CHUNK_SIZE);
        let mut at = window.start + skip;
        while at < window.end {
            let piece = at / u64::from(lengths.default_piece_length());
            let piece = lengths.validate_piece_index(piece.try_into().ok()?)?;
            let start = lengths.piece_offset(piece);
            let end = start + u64::from(lengths.piece_length(piece));
            if self.chunks.is_piece_have(piece)
                || !(req.peer_has_piece)(piece)
                || !self.is_shared_with(piece, req.peer, now)
            {
                at = end;
                continue;
            }
            #[allow(clippy::cast_possible_truncation)]
            let chunks = ((at - start) / chunk_size) as usize
                ..(end.min(window.end) - start).div_ceil(chunk_size) as usize;
            let downloaded = self.chunks.chunk_statuses(piece);
            let inflight = self.inflight.get(&piece);
            for index in chunks.clone().filter(|index| !downloaded[*index]) {
                let ahead = (start + index as u64 * chunk_size).saturating_sub(window.start);
                let state = inflight.map(|inflight| &inflight.chunks[index]);
                let is_open = state.is_none_or(ChunkState::is_open);
                let is_late = !is_open
                    && takes_late
                    && ahead < HURRY
                    && state.is_some_and(|state| state.is_late(req.peer, patience, now));
                if is_open || is_late {
                    return Some(Place {
                        piece,
                        chunks: index..chunks.end,
                        ahead,
                        late: is_late.then_some(patience),
                    });
                }
            }
            at = end;
        }
        None
    }

    /// After a piece has failed its check, one peer alone gets it. Then it is clear who is to blame
    /// if that happens again.
    fn is_shared_with(&self, piece: ValidPieceIndex, peer: PeerHandle, now: Instant) -> bool {
        !self.suspects.contains_key(&piece)
            || self.inflight.get(&piece).is_none_or(|inflight| {
                inflight.owner.is_none_or(|owner| owner == peer)
                    || now.saturating_duration_since(inflight.progress) > STALLED
            })
    }

    /// Notes that a peer is asked for the first chunks of a place, as many as belong together.
    fn ask(
        &mut self,
        peer: PeerHandle,
        place: &Place,
        room: usize,
        now: Instant,
    ) -> Vec<ChunkInfo> {
        let lengths = *self.chunks.get_lengths();
        let piece = place.piece;
        let inflight = self.inflight.entry(piece).or_insert_with(|| {
            self.chunks.reserve_needed_piece(piece);
            InflightPiece::new(lengths.chunks_per_piece(piece) as usize, now)
        });
        if self.suspects.contains_key(&piece) {
            inflight.owner = Some(peer);
        }
        let downloaded = self.chunks.chunk_statuses(piece);
        let mut asked = Vec::with_capacity(room);
        for index in place.chunks.clone().take(room) {
            let state = &mut inflight.chunks[index];
            let is_late = |patience| state.is_late(peer, patience, now);
            let is_wanted =
                !downloaded[index] && (state.is_open() || place.late.is_some_and(is_late));
            #[allow(clippy::cast_possible_truncation)]
            let chunk_index = index as u32;
            let (true, Some(size), Some(offset)) = (
                is_wanted,
                lengths.chunk_size(piece, chunk_index),
                lengths.chunk_offset_in_piece(piece, chunk_index),
            ) else {
                break;
            };
            state.asked.push(Ask { peer, at: now });
            asked.push(ChunkInfo {
                piece_index: piece,
                chunk_index,
                absolute_index: piece.get() * lengths.default_chunks_per_piece() + chunk_index,
                size,
                offset,
            });
        }
        if place.chunks.start <= inflight.cursor {
            inflight.cursor = inflight.cursor.max(place.chunks.start + asked.len());
        }
        asked
    }

    /// Of the pieces in flight that `is_wanted` lets through, the first with an open chunk.
    fn first_open<P>(
        &self,
        req: &AcquireRequest<'_, P>,
        is_wanted: impl Fn(&InflightPiece) -> bool,
    ) -> Option<ValidPieceIndex>
    where
        P: Fn(ValidPieceIndex) -> bool,
    {
        self.inflight
            .iter()
            .filter(|(piece, inflight)| is_wanted(inflight) && (req.peer_has_piece)(**piece))
            .filter(|(piece, inflight)| {
                let downloaded = self.chunks.chunk_statuses(**piece);
                inflight.first_open(downloaded).is_some()
            })
            .map(|(piece, _)| *piece)
            .min_by_key(ValidPieceIndex::get)
    }

    /// The next piece nobody works on. A film goes on behind what its stream reads now, and what
    /// was skipped can wait.
    fn next_queued<P>(&self, req: &AcquireRequest<'_, P>) -> Option<ValidPieceIndex>
    where
        P: Fn(ValidPieceIndex) -> bool,
    {
        let queued = || {
            self.chunks
                .iter_queued_pieces(req.file_priorities, req.file_infos)
                .filter(|piece| (req.peer_has_piece)(*piece))
        };
        let read = req.windows.iter().map(|window| window.end).min();
        read.and_then(|read| {
            let piece = read / u64::from(self.chunks.get_lengths().default_piece_length());
            queued().find(|queued| u64::from(queued.get()) >= piece)
        })
        .or_else(|| queued().next())
    }

    /// Makes the peer the one that gets this piece, and asks it for the next part.
    fn go_on_with(
        &mut self,
        piece: ValidPieceIndex,
        peer: PeerHandle,
        room: usize,
        now: Instant,
    ) -> Acquired {
        let downloaded = self.chunks.chunk_statuses(piece);
        // Something of it may be there from last time.
        let first = self.inflight.get(&piece).map_or_else(
            || downloaded.first_zero(),
            |inflight| inflight.first_open(downloaded),
        );
        let place = Place {
            piece,
            chunks: first.unwrap_or(downloaded.len())..downloaded.len(),
            ahead: 0,
            late: None,
        };
        let chunks = self.ask(peer, &place, room, now);
        if let Some(inflight) = self.inflight.get_mut(&piece)
            && inflight.owner != Some(peer)
        {
            inflight.owner = Some(peer);
            inflight.started = now;
            inflight.progress = now;
        }
        Acquired {
            chunks,
            taken_from: Vec::new(),
        }
    }

    /// Try to steal a piece from a slower peer.
    fn try_steal<P>(
        &mut self,
        req: &AcquireRequest<'_, P>,
        threshold: f64,
        room: usize,
        now: Instant,
    ) -> Option<Acquired>
    where
        P: Fn(ValidPieceIndex) -> bool,
    {
        let min_elapsed = req.peer_avg_time?.mul_f64(threshold);
        let piece = self.slowest(req, |piece| {
            piece.owner.is_some() && now.saturating_duration_since(piece.started) >= min_elapsed
        })?;
        Some(self.take_over(piece, req.peer, room, now))
    }

    /// The piece that others are at for the longest time and that this peer (the stealing one)
    /// actually has, of those that `is_wanted` lets through.
    fn slowest<P>(
        &self,
        req: &AcquireRequest<'_, P>,
        is_wanted: impl Fn(&InflightPiece) -> bool,
    ) -> Option<ValidPieceIndex>
    where
        P: Fn(ValidPieceIndex) -> bool,
    {
        self.inflight
            .iter()
            .filter(|(_, inflight)| inflight.owner != Some(req.peer) && is_wanted(inflight))
            .filter(|(piece, _)| (req.peer_has_piece)(**piece))
            .filter(|(piece, inflight)| {
                inflight.is_missing_something(self.chunks.chunk_statuses(**piece))
            })
            .min_by_key(|(_, inflight)| inflight.started)
            .map(|(piece, _)| *piece)
    }

    /// Hands a piece to another peer, with everything that has not arrived yet.
    fn take_over(
        &mut self,
        piece: ValidPieceIndex,
        peer: PeerHandle,
        room: usize,
        now: Instant,
    ) -> Acquired {
        let mut taken_from = Vec::new();
        if let Some(inflight) = self.inflight.get_mut(&piece) {
            taken_from.extend(inflight.owner.filter(|owner| *owner != peer));
            for chunk in &mut inflight.chunks {
                chunk.asked.retain(|ask| {
                    if ask.peer != peer && !taken_from.contains(&ask.peer) {
                        taken_from.push(ask.peer);
                    }
                    ask.peer == peer
                });
            }
            inflight.owner = Some(peer);
            inflight.started = now;
            inflight.progress = now;
            inflight.cursor = 0;
        }
        Acquired {
            taken_from: taken_from.into_iter().map(|peer| (peer, piece)).collect(),
            ..self.go_on_with(piece, peer, room, now)
        }
    }

    // === ARRIVAL ===

    /// Whether a chunk that a peer has sent is still missing. If so, the caller has to write it and
    /// then call [`Self::end_write`]. Until then nobody else gets to write it, so a second copy
    /// never ends up over data that was already checked.
    pub fn begin_write(&mut self, peer: PeerHandle, chunk: &ChunkInfo) -> bool {
        let now = Instant::now();
        self.flow.add(now);
        let index = chunk.chunk_index as usize;
        let Some(inflight) = self.inflight.get_mut(&chunk.piece_index) else {
            return false;
        };
        let Some(state) = inflight.chunks.get_mut(index) else {
            return false;
        };
        if let Some(position) = state.asked.iter().position(|ask| ask.peer == peer) {
            let ask = state.asked.remove(position);
            let took = now.saturating_duration_since(ask.at).as_secs_f64();
            self.latency = Some(
                self.latency
                    .map_or(took, |usual| 0.95 * usual + 0.05 * took),
            );
        }
        if state.is_writing || self.chunks.chunk_statuses(chunk.piece_index)[index] {
            return false;
        }
        state.is_writing = true;
        state.sender = Some(peer);
        inflight.progress = now;
        true
    }

    /// Marks a chunk as downloaded, once it is written. Returns the piece if that was the last one,
    /// and which peers do not have to send the chunk any more.
    ///
    /// Note: Does NOT mark the piece as downloaded - caller should do hash check
    /// and then call `mark_piece_hash_ok` or `mark_piece_hash_failed`.
    pub fn end_write(
        &mut self,
        piece: &Piece<ByteBuf<'_>>,
        chunk: &ChunkInfo,
    ) -> Option<(Option<Finished>, Vec<PeerHandle>)> {
        let result = self.chunks.mark_chunk_downloaded(piece)?;
        let mut others = Vec::new();
        if let Some(inflight) = self.inflight.get_mut(&chunk.piece_index)
            && let Some(state) = inflight.chunks.get_mut(chunk.chunk_index as usize)
        {
            state.is_writing = false;
            others.extend(state.asked.drain(..).map(|ask| ask.peer));
        }
        let finished = match result {
            // Remove from inflight to prevent others from stealing it during hash check.
            ChunkMarkingResult::Completed => self.take_inflight(chunk.piece_index),
            ChunkMarkingResult::PreviouslyCompleted | ChunkMarkingResult::NotCompleted => None,
        };
        Some((finished, others))
    }

    /// Remove piece from inflight tracking, after all chunks were received.
    fn take_inflight(&mut self, piece: ValidPieceIndex) -> Option<Finished> {
        let inflight = self.inflight.remove(&piece)?;
        Some(Finished {
            elapsed: inflight.started.elapsed(),
            owner: inflight.owner,
            senders: inflight.chunks.iter().map(|chunk| chunk.sender).collect(),
        })
    }

    /// Mark piece as downloaded after successful hash verification. If it failed before, returns
    /// what was wrong then, to compare it with what is right.
    pub fn mark_piece_hash_ok(&mut self, piece: ValidPieceIndex) -> Option<Attempt> {
        self.chunks.mark_piece_downloaded(piece);
        let failed = self.suspects.remove(&piece);
        self.chunks.set_careful(!self.suspects.is_empty());
        failed
    }

    /// Mark piece as failed after hash verification failure - requeues the piece. `attempt` says
    /// who sent what, if it is not clear whose fault it was.
    pub fn mark_piece_hash_failed(&mut self, piece: ValidPieceIndex, attempt: Option<Attempt>) {
        self.chunks.mark_piece_broken_if_not_have(piece);
        if let Some(attempt) = attempt {
            self.suspects.insert(piece, attempt);
        }
        self.chunks.set_careful(!self.suspects.is_empty());
    }

    /// Opens everything to others that a peer was asked for (on peer death, and when it chokes us,
    /// because then it forgets all requests). What has arrived stays.
    ///
    /// Returns the number of pieces that were left unfinished.
    pub fn release(
        &mut self,
        peer: PeerHandle,
        requests: impl IntoIterator<Item = ChunkInfo>,
    ) -> usize {
        for chunk in requests {
            let index = chunk.chunk_index as usize;
            if let Some(inflight) = self.inflight.get_mut(&chunk.piece_index)
                && let Some(state) = inflight.chunks.get_mut(index)
            {
                state.asked.retain(|ask| ask.peer != peer);
                inflight.cursor = inflight.cursor.min(index);
            }
        }
        let mut count = 0;
        for inflight in self.inflight.values_mut() {
            if inflight.owner == Some(peer) {
                inflight.owner = None;
                count += 1;
            }
        }
        count
    }

    // === QUERIES ===

    /// Check if a piece is currently in-flight.
    #[cfg(test)]
    fn is_inflight(&self, piece: ValidPieceIndex) -> bool {
        self.inflight.contains_key(&piece)
    }

    /// Get the number of pieces currently in-flight.
    #[cfg(test)]
    fn inflight_count(&self) -> usize {
        self.inflight.len()
    }

    // === PASS-THROUGH METHODS ===

    /// Update which files are selected for download.
    pub fn update_only_files(
        &mut self,
        file_infos: &FileInfos,
        new_only_files: &HashSet<usize>,
    ) -> anyhow::Result<crate::chunk_tracker::HaveNeededSelected> {
        let result = self.chunks.update_only_files(file_infos, new_only_files)?;
        // Newly selected pieces start over in the queue, and a piece is in one state only.
        self.inflight
            .retain(|piece, _| !self.chunks.is_piece_queued(*piece));
        Ok(result)
    }

    /// Update per-file have bytes when a piece completes. Returns remaining bytes for the file.
    pub fn update_file_have_on_piece_completed(
        &mut self,
        piece_id: ValidPieceIndex,
        file_id: usize,
        file_info: &FileInfo,
    ) -> u64 {
        self.chunks
            .update_file_have_on_piece_completed(piece_id, file_id, file_info)
    }

    /// Flush the have pieces bitfield to disk.
    pub fn flush_have_pieces(&mut self, flush_async: bool) -> anyhow::Result<()> {
        self.chunks.get_have_pieces_mut().flush(flush_async)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{bitv::BitV as BitVTrait, type_aliases::BF};
    use librqbit_core::lengths::Lengths;
    use std::net::{IpAddr, Ipv4Addr, SocketAddr};

    const CHUNK: u64 = CHUNK_SIZE as u64;

    fn peer(id: u8) -> PeerHandle {
        SocketAddr::new(IpAddr::V4(Ipv4Addr::new(127, 0, 0, id)), 6881)
    }

    /// A torrent with a single file, all of it selected.
    struct Fixture {
        tracker: PieceTracker,
        file_infos: FileInfos,
        file_priorities: FilePriorities,
        windows: Vec<Range<u64>>,
        now: Instant,
    }

    impl Fixture {
        fn new(num_pieces: u32, chunks_per_piece: u32) -> Self {
            let piece_length = CHUNK_SIZE * chunks_per_piece;
            let len = piece_length as u64 * num_pieces as u64;
            let lengths = Lengths::new(len, piece_length).unwrap();
            let bf_len = lengths.piece_bitfield_bytes();
            // No pieces downloaded yet (empty have)
            let have = BF::from_boxed_slice(vec![0u8; bf_len].into_boxed_slice());
            let mut selected = BF::from_boxed_slice(vec![0u8; bf_len].into_boxed_slice());
            selected[..num_pieces as usize].fill(true);
            let file_infos = vec![FileInfo {
                relative_filename: "test.dat".into(),
                offset_in_torrent: 0,
                len,
                piece_range: 0..num_pieces,
                attrs: Default::default(),
            }];
            let chunks = ChunkTracker::new(have.into_dyn(), selected, lengths, &file_infos);
            Self {
                tracker: PieceTracker::new(chunks.unwrap()),
                file_priorities: vec![0],
                file_infos,
                windows: Vec::new(),
                now: Instant::now(),
            }
        }

        /// A stream that reads from this chunk on.
        fn stream(&mut self, chunk: u64, chunks: u64) {
            self.windows.push(chunk * CHUNK..(chunk + chunks) * CHUNK);
        }

        fn wait(&mut self, seconds: f64) {
            self.now += Duration::from_secs_f64(seconds);
        }

        fn ask(
            &mut self,
            id: u8,
            avg: Option<Duration>,
            expected: Option<Duration>,
            peer_has_piece: impl Fn(ValidPieceIndex) -> bool,
        ) -> Acquired {
            self.tracker.acquire_at(
                &AcquireRequest {
                    peer: peer(id),
                    peer_avg_time: avg,
                    room: 100,
                    expected,
                    windows: &self.windows,
                    file_priorities: &self.file_priorities,
                    file_infos: &self.file_infos,
                    peer_has_piece,
                },
                self.now,
            )
        }

        /// What a peer that has everything is asked for, as chunks counted from the start.
        fn next(&mut self, id: u8) -> Vec<u32> {
            absolute(&self.ask(id, None, None, |_| true).chunks)
        }

        /// A chunk arrives. Tells what `end_write` returns, or nothing if it was not needed.
        fn arrive(&mut self, id: u8, chunk: u32) -> Option<(Option<Finished>, Vec<PeerHandle>)> {
            let lengths = *self.tracker.chunks().get_lengths();
            let per_piece = lengths.default_chunks_per_piece();
            let index = lengths.validate_piece_index(chunk / per_piece).unwrap();
            let chunk = lengths
                .iter_chunk_infos(index)
                .nth((chunk % per_piece) as usize)
                .unwrap();
            if !self.tracker.begin_write(peer(id), &chunk) {
                return None;
            }
            let data = vec![0; chunk.size as usize];
            let piece = Piece::from_data(index.get(), chunk.offset, data.as_slice().into());
            Some(self.tracker.end_write(&piece, &chunk).unwrap())
        }

        fn piece(&self, index: u32) -> ValidPieceIndex {
            let lengths = self.tracker.chunks().get_lengths();
            lengths.validate_piece_index(index).unwrap()
        }
    }

    fn absolute(chunks: &[ChunkInfo]) -> Vec<u32> {
        chunks.iter().map(|chunk| chunk.absolute_index).collect()
    }

    #[test]
    fn pieces_come_from_one_peer_when_nobody_watches() {
        let mut f = Fixture::new(5, 8);
        // In the order first, last, middle.
        assert_eq!(f.next(1), [0, 1, 2, 3]);
        assert_eq!(f.next(2), [32, 33, 34, 35]);
        assert_eq!(f.next(1), [4, 5, 6, 7]);
        assert_eq!(f.next(1), [8, 9, 10, 11]);
        assert_eq!(f.next(2), [36, 37, 38, 39]);
        assert_eq!(f.tracker.inflight_count(), 3);
    }

    #[test]
    fn peers_only_get_what_they_have() {
        let mut f = Fixture::new(5, 1);
        let got = f.ask(1, None, None, |piece| piece.get() == 2);
        assert_eq!(absolute(&got.chunks), [2]);
        assert!(f.ask(1, None, None, |_| false).chunks.is_empty());
        f.stream(0, 5);
        let got = f.ask(1, None, None, |piece| piece.get() == 3);
        assert_eq!(absolute(&got.chunks), [3]);
    }

    #[test]
    fn a_piece_is_complete_once_all_chunks_are() {
        let mut f = Fixture::new(5, 2);
        let piece = f.piece(0);
        assert_eq!(f.next(1), [0, 1]);
        assert!(f.arrive(1, 0).unwrap().0.is_none());
        assert!(f.arrive(1, 0).is_none(), "it is there already");
        let finished = f.arrive(1, 1).unwrap().0.expect("complete");
        assert_eq!(finished.owner, Some(peer(1)));
        assert_eq!(finished.senders, [Some(peer(1)); 2]);
        assert!(!f.tracker.is_inflight(piece));
        assert!(!f.tracker.chunks().is_piece_have(piece));
        assert!(f.tracker.mark_piece_hash_ok(piece).is_none());
        assert!(f.tracker.chunks().is_piece_have(piece));
    }

    #[test]
    fn a_failed_piece_starts_over() {
        let mut f = Fixture::new(1, 2);
        let piece = f.piece(0);
        assert_eq!(f.next(1), [0, 1]);
        f.arrive(1, 0);
        f.arrive(1, 1);
        assert!(f.next(2).is_empty(), "it is being checked");
        f.tracker.mark_piece_hash_failed(piece, None);
        assert_eq!(f.next(2), [0, 1]);
    }

    #[test]
    fn others_go_on_with_what_a_peer_leaves_behind() {
        let mut f = Fixture::new(5, 8);
        assert_eq!(f.next(1), [0, 1, 2, 3]);
        assert_eq!(f.next(2), [32, 33, 34, 35]);
        f.arrive(1, 0);
        f.arrive(1, 1);
        let piece = f.piece(0);
        let asked: Vec<_> = f
            .tracker
            .chunks()
            .get_lengths()
            .iter_chunk_infos(piece)
            .collect();
        assert_eq!(f.tracker.release(peer(1), asked[2..4].iter().copied()), 1);
        // The two that arrived are not asked for again.
        assert_eq!(f.next(3), [2, 3, 4, 5]);
        assert_eq!(f.next(2), [36, 37, 38, 39]);
    }

    #[test]
    fn pausing_puts_everything_back() {
        let mut f = Fixture::new(5, 4);
        assert_eq!((f.next(1)[0], f.next(1)[0], f.next(1)[0]), (0, 16, 4));
        f.arrive(1, 0);
        // This one is complete, but the check does not get to its end.
        for chunk in 4..8 {
            f.arrive(1, chunk);
        }
        assert_eq!(f.tracker.inflight_count(), 2);
        f.tracker = PieceTracker::new(f.tracker.into_chunks());
        assert_eq!(f.next(2), [1, 2, 3], "one chunk of it is there");
        assert_eq!(f.next(2), [16, 17, 18, 19]);
        assert_eq!(f.next(2), [4, 5, 6, 7]);

        // The same for somebody who starts again later.
        f.arrive(2, 1);
        f.arrive(2, 5);
        let progress = f.tracker.into_chunks().progress();
        let mut f = Fixture::new(5, 4);
        let lengths = *f.tracker.chunks().get_lengths();
        assert!(ChunkTracker::pieces_of_progress(&lengths, &progress).is_some());
        assert!(ChunkTracker::pieces_of_progress(&lengths, &progress[1..]).is_none());
        let mut chunks = f.tracker.into_chunks();
        chunks.go_on_from(&progress);
        f.tracker = PieceTracker::new(chunks);
        assert_eq!(f.tracker.chunks().readable(f.piece(0), 0), 2 * CHUNK_SIZE);
        assert_eq!(f.next(1), [2, 3]);
        assert!(f.arrive(1, 2).unwrap().0.is_none());
        let finished = f.arrive(1, 3).unwrap().0.expect("complete");
        assert_eq!(finished.senders, [None, None, Some(peer(1)), Some(peer(1))]);
    }

    #[test]
    fn all_peers_fetch_what_a_stream_reads_next() {
        let mut f = Fixture::new(10, 16);
        f.stream(36, 40);
        assert_eq!(f.next(1), [36, 37, 38, 39]);
        assert_eq!(f.next(2), [40, 41, 42, 43]);
        assert_eq!(f.next(3), [44, 45, 46, 47]);
        assert_eq!(f.next(1), [48, 49, 50, 51]);
        assert_eq!(f.tracker.inflight_count(), 2);
        // Chunks that somebody gave up come first again.
        let asked = f.piece(2);
        let asked: Vec<_> = f
            .tracker
            .chunks()
            .get_lengths()
            .iter_chunk_infos(asked)
            .collect();
        f.tracker.release(peer(2), asked[8..12].iter().copied());
        assert_eq!(f.next(3), [40, 41, 42, 43]);
        // Several peers sent something for it.
        for (id, chunks) in [(1, 36..40), (3, 40..48)] {
            for chunk in chunks {
                f.arrive(id, chunk);
            }
        }
        // What is in front of the stream is not needed now, but the piece has to be completed.
        f.windows.clear();
        assert_eq!(f.next(4), [32, 33, 34, 35]);
        let finished = (32..36).filter_map(|chunk| f.arrive(4, chunk).unwrap().0);
        let finished: Vec<_> = finished.collect();
        assert_eq!(finished[0].senders.len(), 16);
        let senders = [1, 1, 1, 1, 3].map(|id| Some(peer(id)));
        assert_eq!(finished[0].senders[4..9], senders);
    }

    #[test]
    fn two_streams_take_turns() {
        let mut f = Fixture::new(10, 16);
        f.stream(0, 100);
        f.stream(150, 10);
        let mut got: Vec<_> = (1..5).map(|id| f.next(id)[0]).collect();
        got.sort_unstable();
        assert_eq!(got, [0, 4, 150, 154]);
    }

    #[test]
    fn behind_the_streams_the_film_goes_on() {
        let mut f = Fixture::new(10, 4);
        f.stream(20, 4);
        assert_eq!(f.next(1), [20, 21, 22, 23]);
        // The last piece first, then what comes after the window, and only then the beginning.
        assert_eq!(f.next(2), [36, 37, 38, 39]);
        assert_eq!(f.next(3), [24, 25, 26, 27]);
        for piece in [7, 8, 0, 1] {
            assert_eq!(f.next(4)[0], piece * 4);
        }
    }

    #[test]
    fn late_chunks_are_asked_for_again() {
        let mut f = Fixture::new(4, 16);
        f.stream(0, 8);
        assert_eq!(f.next(1), [0, 1, 2, 3]);
        assert_eq!(f.next(2), [4, 5, 6, 7]);
        f.wait(1.0);
        assert_eq!(f.next(3)[0], 8, "too early");
        f.wait(1.5);
        assert_eq!(f.next(2), [0, 1, 2, 3]);
        assert_eq!(f.next(1), [4, 5, 6, 7], "never twice from the same one");
        assert!(f.next(3)[0] > 7, "only just asked again");

        // The first one to answer wins, and the other one can stop.
        let (finished, others) = f.arrive(2, 0).unwrap();
        assert!(finished.is_none());
        assert_eq!(others, [peer(1)]);
        assert!(f.arrive(1, 0).is_none());

        // Somebody who is fast need not wait that long.
        let mut f = Fixture::new(4, 16);
        f.stream(0, 4);
        assert_eq!(f.next(1), [0, 1, 2, 3]);
        f.wait(0.6);
        let fast = Some(Duration::from_millis(100));
        let got = f.ask(2, None, fast, |_| true);
        assert_eq!(absolute(&got.chunks), [0, 1, 2, 3]);
    }

    #[test]
    fn slow_peers_get_what_is_needed_later() {
        let mut f = Fixture::new(10, 16);
        f.stream(0, 100);
        // 40 chunks a second, all together.
        f.tracker.flow = Flow {
            level: 40.0,
            at: f.now,
        };
        f.tracker.latency = Some(0.5);
        let got = f.ask(1, None, Some(Duration::from_secs(2)), |_| true);
        assert_eq!(got.chunks[0].absolute_index, 40);
        // Never further than half of what the stream needs.
        let got = f.ask(2, None, Some(Duration::from_secs(60)), |_| true);
        assert_eq!(got.chunks[0].absolute_index, 50);
        let got = f.ask(3, None, Some(Duration::from_millis(900)), |_| true);
        assert_eq!(got.chunks[0].absolute_index, 0);
    }

    #[test]
    fn faster_peers_steal_only_what_they_have() {
        let mut f = Fixture::new(5, 1);
        assert_eq!((f.next(1), f.next(1)), (vec![0], vec![4]));
        f.wait(0.1);
        // It would be done in a tenth of that time, but has only one of the two pieces.
        let avg = Some(Duration::from_millis(5));
        let got = f.ask(2, avg, None, |piece| piece.get() == 4);
        assert_eq!(absolute(&got.chunks), [4]);
        assert_eq!(got.taken_from, [(peer(1), f.piece(4))]);
        // The one who had it has to stop, and what it still sends is only taken if it is first.
        assert!(f.arrive(2, 4).unwrap().1.is_empty());
        assert!(f.arrive(1, 4).is_none());
        // Someone who is not much faster gets a new piece instead.
        let avg = Some(Duration::from_millis(50));
        let got = f.ask(3, avg, None, |_| true);
        assert_eq!(absolute(&got.chunks), [1]);
        assert!(got.taken_from.is_empty());
    }

    #[test]
    fn stalled_pieces_find_somebody_else() {
        let mut f = Fixture::new(1, 4);
        assert_eq!(f.next(1), [0, 1, 2, 3]);
        f.arrive(1, 0);
        assert!(f.next(2).is_empty());
        f.wait(STALLED.as_secs_f64() + 1.0);
        let got = f.ask(2, None, None, |_| true);
        assert_eq!(absolute(&got.chunks), [1, 2, 3]);
        assert_eq!(got.taken_from, [(peer(1), f.piece(0))]);
    }

    #[test]
    fn after_a_failure_one_peer_gets_the_piece() {
        let mut f = Fixture::new(3, 8);
        f.stream(0, 16);
        assert_eq!(f.next(1), [0, 1, 2, 3]);
        assert_eq!(f.next(2), [4, 5, 6, 7]);
        for (id, chunk) in (0..4).map(|n| (1, n)).chain((4..8).map(|n| (2, n))) {
            f.arrive(id, chunk);
        }
        let piece = f.piece(0);
        assert_eq!(
            f.tracker.chunks().readable(piece, 100),
            8 * CHUNK_SIZE - 100
        );
        let attempt: Attempt = vec![(Some(peer(1)), 7), (Some(peer(2)), 8)];
        f.tracker
            .mark_piece_hash_failed(piece, Some(attempt.clone()));

        // From now on streams wait until a piece is checked.
        assert_eq!(f.next(3), [0, 1, 2, 3]);
        assert_eq!(f.next(1), [8, 9, 10, 11], "it belongs to another one");
        assert_eq!(f.next(3), [4, 5, 6, 7]);
        for chunk in 0..7 {
            f.arrive(3, chunk);
        }
        assert_eq!(f.tracker.chunks().readable(piece, 0), 0);
        let finished = f.arrive(3, 7).unwrap().0.expect("complete");
        assert!(
            finished
                .senders
                .iter()
                .all(|sender| *sender == Some(peer(3)))
        );
        assert_eq!(f.tracker.mark_piece_hash_ok(piece), Some(attempt));
        assert_eq!(f.tracker.chunks().readable(piece, 0), 8 * CHUNK_SIZE);
        // All is well again.
        f.arrive(1, 8);
        assert_eq!(f.tracker.chunks().readable(f.piece(1), 0), CHUNK_SIZE);
    }

    #[test]
    fn streams_read_as_far_as_there_is_something() {
        let mut f = Fixture::new(2, 4);
        f.stream(0, 8);
        f.next(1);
        let piece = f.piece(0);
        f.arrive(1, 1);
        f.arrive(1, 2);
        let readable = |f: &Fixture, offset| f.tracker.chunks().readable(piece, offset);
        assert_eq!(readable(&f, 0), 0);
        assert_eq!(readable(&f, CHUNK_SIZE), 2 * CHUNK_SIZE);
        assert_eq!(readable(&f, 2 * CHUNK_SIZE + 5), CHUNK_SIZE - 5);
        assert_eq!(readable(&f, 3 * CHUNK_SIZE), 0);
        f.arrive(1, 0);
        assert_eq!(readable(&f, 0), 3 * CHUNK_SIZE);
    }

    #[test]
    fn selecting_a_file_again_leaves_every_piece_in_one_state() {
        let mut f = Fixture::new(4, 4);
        f.tracker
            .update_only_files(&f.file_infos, &HashSet::new())
            .unwrap();
        // A stream reads from it although it is not selected.
        f.stream(0, 4);
        assert_eq!(f.next(1), [0, 1, 2, 3]);
        assert!(f.next(1).is_empty());
        f.arrive(1, 0);
        let all = HashSet::from([0]);
        f.tracker.update_only_files(&f.file_infos, &all).unwrap();
        assert_eq!(f.tracker.inflight_count(), 0);
        assert_eq!(f.next(2), [0, 1, 2, 3]);
        assert!(f.arrive(1, 1).is_some(), "still welcome");
    }

    #[test]
    fn the_flow_is_what_arrives_in_a_second() {
        let start = Instant::now();
        let mut flow = Flow::new(start);
        for n in 1..=1000 {
            flow.add(start + Duration::from_millis(20 * n));
        }
        let end = start + Duration::from_secs(20);
        assert!((flow.level(end) - 50.0).abs() < 1.5, "{}", flow.level(end));
        assert!(flow.level(end + Duration::from_secs(5)) < 1.0);
    }
}

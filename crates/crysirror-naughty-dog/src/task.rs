// SPDX-License-Identifier: MPL-2.0
//! The game task graph (`tasks.bin` `*task-graph*`, type `game-task-graph`).
//!
//! The graph is `{node map, node edges}`; a map is `{count, [(name, value)]}`
//! sorted by `StringId` and an edge list `{count, [(from, to)]}` uses the
//! pseudo-tasks `%start` and `%end`. A `game-task-node` is `{name, world,
//! ss-module}` (each as string pointer and `StringId`), its subnode map and
//! subnode edges. A `game-task-subnode` holds name, title, level part
//! (`pak22.txt` level), a combined name, checkpoint data and at +0x28 a
//! `continue` record whose first string names the player's continue
//! spawner and +0x38 the companion's. The subnode's +0x38 is a start
//! lambda and +0x40 its task-manager record ([`Manager`]). Completion is derived from the
//! edges: only strict transitive predecessors of the current subnode
//! (and nodes preceding its chapter) are already complete. A sibling
//! fork can reach a later join in fewer edges than the gameplay route. The PPU tracks completion as
//! progress state; starting from a checkpoint equals this ordering.
use crate::dc::{Dc, sid};
use anyhow::{Context, Result, ensure};
use std::collections::{HashMap, HashSet, VecDeque};

/// What a subnode presents (+0x40 record `{?, type, flag, params, name
/// string, name}`).
#[derive(Clone, Debug, PartialEq)]
pub enum Manager {
    None,
    /// `TaskManagerPlayMovie`: `movie1/NAME.m2v`.
    PlayMovie(String),
    /// `TaskManagerMessageDialog`: a text catalog key.
    MessageDialog(String),
    /// `TaskManagerMainMenu`.
    MainMenu,
    Other(u32),
}

#[derive(Clone, Debug)]
pub struct Subnode {
    pub name: String,
    pub id: u32,
    /// `pak22.txt` level of the subnode.
    pub level: String,
    /// Continuation spawners (subnode +0x28: `{string, StringId}` slots):
    /// the player's at +0, allies' (`continue-flynn-…`, `continue-ally-…`,
    /// `continue-rescuer-…`) at +0x08…+0x48 and the camera's at +0x50.
    pub continue_player: Option<String>,
    pub continue_allies: Vec<String>,
    /// Named actors backed by checkpoint-specific continue spawners. The
    /// canonical role comes from the slot, not the spawner's display name.
    pub continue_roles: Vec<(u32, String)>,
    pub continue_camera: Option<String>,
    /// Optional SsProcess script StringId started by GameTaskSubnodePlay (+0x30).
    pub state_script: Option<u32>,
    pub manager: Manager,
    /// Script lambda run when the subnode starts (+0x38).
    pub on_start: Option<u32>,
    pub on_end: Option<u32>,
    pub address: u32,
}

#[derive(Clone, Debug)]
pub struct Node {
    pub name: String,
    pub id: u32,
    pub world: String,
    /// The node's state-script module (`ss-…`).
    pub ss_module: String,
    pub subnodes: Vec<Subnode>,
    /// Subnode ids in `%start`-first order.
    pub order: Vec<u32>,
    /// Subnode `(from, to)` edges.
    pub edges: Vec<(u32, u32)>,
    pub address: u32,
}

#[derive(Clone, Debug, Default)]
pub struct Graph {
    pub nodes: Vec<Node>,
    node_edges: Vec<(u32,u32)>,
    /// Node ids in `%start`-first order.
    pub order: Vec<u32>,
}

fn string(dc: &Dc, ptr_at: u32) -> Result<String> {
    match dc.mem.u32(ptr_at)? {
        0 => Ok(String::new()),
        p => dc.mem.cstr(p),
    }
}

fn map(dc: &Dc, at: u32) -> Result<Vec<(u32, u32)>> {
    let (n, e) = (dc.mem.u32(at)?, dc.mem.u32(at + 4)?);
    ensure!(n < 4096, "task map size");
    (0..n).map(|i| Ok((dc.mem.u32(e + 8 * i)?, dc.mem.u32(e + 8 * i + 4)?))).collect()
}

/// Breadth-first order of an edge list from `%start`, excluding the
/// pseudo-tasks.
fn order(edges: &[(u32, u32)]) -> Vec<u32> {
    let (start, end) = (sid("%start"), sid("%end"));
    let mut next: HashMap<u32, Vec<u32>> = HashMap::new();
    for (a, b) in edges {
        next.entry(*a).or_default().push(*b);
    }
    let (mut out, mut seen, mut queue) = (Vec::new(), HashSet::new(), VecDeque::from([start]));
    while let Some(t) = queue.pop_front() {
        for n in next.get(&t).into_iter().flatten() {
            if seen.insert(*n) {
                if *n != end {
                    out.push(*n);
                }
                queue.push_back(*n);
            }
        }
    }
    out
}

impl Graph {
    pub fn read(dc: &Dc) -> Result<Self> {
        let g = *dc.symbols.get(&sid("*task-graph*")).context("tasks module is not loaded")?;
        ensure!(dc.mem.type_of(g)? == sid("game-task-graph"), "*task-graph* type");
        let mut nodes = Vec::new();
        for (id, n) in map(dc, dc.mem.u32(g)?)? {
            let mut subnodes = Vec::new();
            for (sid_, s) in map(dc, dc.mem.u32(n + 0x18)?)? {
                let cont = dc.mem.u32(s + 0x28)?;
                let opt = |at: u32| -> Result<Option<String>> { Ok(if cont == 0 { None } else { Some(string(dc, cont + at)?).filter(|s| !s.is_empty()) }) };
                let manager = match dc.mem.u32(s + 0x40)? {
                    0 => Manager::None,
                    r => match dc.mem.u32(r + 4)? {
                        t if t == sid("none") => Manager::None,
                        t if t == sid("TaskManagerPlayMovie") => Manager::PlayMovie(string(dc, r + 0x10)?),
                        t if t == sid("TaskManagerMessageDialog") => Manager::MessageDialog(string(dc, r + 0x10)?),
                        t if t == sid("TaskManagerMainMenu") => Manager::MainMenu,
                        t => Manager::Other(t),
                    },
                };
                let callback = |offset| -> Result<Option<u32>> {
                    let lambda = dc.mem.u32(s + offset)?;
                    if lambda == 0 { return Ok(None); }
                    ensure!(dc.mem.type_of(lambda)? == crate::dc::TYPE_SCRIPT_LAMBDA, "invalid task callback at +{offset:#x}");
                    Ok(Some(lambda))
                };
                let mut continue_roles = Vec::new();
                // In tasks.bin the +0x20 slot holds Elena and +0x28 Chloe.
                // Both also contain generically named "continue-ally" spawners.
                // +0x48 supplies Flynn: all 24 museum cast records use continue-flynn-*;
                // the later gompa-tunnel-with-flynn uses a generic ally spawner.
                for (offset, role) in [(0x20, "elena"), (0x28, "chloe"), (0x38, "rescuer"), (0x48, "flynn")] {
                    if let Some(spawner) = opt(offset)? { continue_roles.push((sid(role), spawner)); }
                }
                subnodes.push(Subnode { name: string(dc, s)?, id: sid_, level: string(dc, s + 0x10)?, continue_player: opt(0)?, continue_allies: (0x08..=0x48).step_by(8).map(opt).collect::<Result<Vec<_>>>()?.into_iter().flatten().collect(), continue_roles, continue_camera: opt(0x50)?, state_script: Some(dc.mem.u32(s + 0x30)?).filter(|v| *v != 0), manager, on_start: callback(0x38)?, on_end: callback(0x3c)?, address: s });
            }
            let edges = map(dc, dc.mem.u32(n + 0x1c)?)?;
            nodes.push(Node { name: string(dc, n)?, id, world: string(dc, n + 8)?, ss_module: string(dc, n + 0x10)?, subnodes, order: order(&edges), edges, address: n });
        }
        let edges = map(dc, dc.mem.u32(g + 4)?)?;
        Ok(Self { nodes, order: order(&edges), node_edges:edges })
    }

    pub fn node(&self, id: u32) -> Option<&Node> {
        self.nodes.iter().find(|n| n.id == id)
    }

    pub fn find_in_node(&self, chapter: u32, subnode: u32) -> Option<(usize, usize)> {
        let i = self.nodes.iter().position(|n| n.id == chapter)?;
        Some((i, self.nodes[i].subnodes.iter().position(|s| s.id == subnode)?))
    }

    /// Notebook/checkpoint order from the authored graph, preserving the chapter
    /// for repeated subnode names (notably the two visits to the train wreck).
    pub fn ordered_subnodes(&self) -> Vec<(usize, usize)> {
        self.order.iter().filter_map(|id| self.nodes.iter().position(|n| n.id == *id))
            .flat_map(|i| self.nodes[i].order.iter().filter_map(move |id|
                self.nodes[i].subnodes.iter().position(|s| s.id == *id).map(|j| (i, j))))
            .collect()
    }

    /// `(node, subnode)` of a subnode name.
    pub fn find(&self, subnode: u32) -> Option<(usize, usize)> {
        self.nodes.iter().enumerate().find_map(|(i, n)| n.subnodes.iter().position(|s| s.id == subnode).map(|j| (i, j)))
    }

    /// The first subnode of a node in task order.
    pub fn first(&self, node: usize) -> Option<usize> {
        let n = &self.nodes[node];
        n.order.iter().find_map(|id| n.subnodes.iter().position(|s| s.id == *id))
    }

    fn predecessors(edges:&[(u32,u32)], current:u32)->HashSet<u32> {
        let mut parents:HashMap<u32,Vec<u32>>=HashMap::new();
        for &(a,b) in edges {parents.entry(b).or_default().push(a);}
        let mut out=HashSet::new();let mut visit=vec![current];
        while let Some(node)=visit.pop(){for &p in parents.get(&node).into_iter().flatten(){
            if p!=current && out.insert(p){visit.push(p);}
        }}
        out
    }

    /// Rebuild original task records for a checkpoint. Traversal listing
    /// order is not a timeline: a short parallel AI arm can reach a join
    /// before the middle of the long foreground arm has been enumerated.
    pub(crate) fn completed_at(&self, (node,sub):(usize,usize))->HashSet<(usize,usize)> {
        let n=&self.nodes[node];
        let chapters=Self::predecessors(&self.node_edges,n.id);
        let earlier=Self::predecessors(&n.edges,n.subnodes[sub].id);
        self.nodes.iter().enumerate().flat_map(|(i,g)|{
            let chapter=chapters.contains(&g.id);
            let earlier=&earlier;
            g.subnodes.iter().enumerate().filter_map(move |(j,s)|
                (chapter || (i==node && earlier.contains(&s.id))).then_some((i,j)))
        }).collect()
    }

    /// Whether a foreground checkpoint has already completed this task.
    pub fn before(&self, sub: (usize, usize), current: (usize, usize)) -> bool {
        self.completed_at(current).contains(&sub)
    }

    /// Concurrent script-only arms of a fork while this foreground subnode is
    /// between the fork and its join. They have no player continue or presentation
    /// manager but can name a level already resident in the foreground. The movie leading into the Shambhala courtyard
    /// forks into the pre-combat checkpoint AND a region-addressable AI process.
    /// Reconstructing this scope also works when resuming the checkpoint.
    pub(crate) fn parallel_scripts(&self, (node, sub): (usize, usize)) -> Vec<(usize, usize)> {
        let n = &self.nodes[node];
        let here = n.subnodes[sub].id;
        let earlier=Self::predecessors(&n.edges,here);
        let mut result = Vec::new();
        for (j, side) in n.subnodes.iter().enumerate() {
            // A parallel process may name a resident level (retail train-wreck
            // weather and warzone AI do). The absence of a continue spawner,
            // not an empty level name, distinguishes these from a foreground
            // checkpoint. The owner checks residency before starting it.
            if j == sub || side.continue_player.is_some() || side.manager != Manager::None ||
                side.state_script.is_none() || side.on_start.is_some() || side.on_end.is_some() { continue; }
            let joins: HashSet<_> = n.edges.iter().filter(|(a, _)| *a == side.id).map(|(_, b)| *b).collect();
            if joins.is_empty() || joins.contains(&here) || !joins.is_disjoint(&earlier) { continue; }
            let parents: HashSet<_> = n.edges.iter().filter(|(_, b)| *b == side.id).map(|(a, _)| *a).collect();
            let mut queue: VecDeque<_> = n.edges.iter().filter(|(a, b)| parents.contains(a) && *b != side.id)
                .map(|(_, b)| *b).collect();
            let mut visited = HashSet::new();
            while let Some(id) = queue.pop_front() {
                if id == side.id || joins.contains(&id) || !visited.insert(id) { continue; }
                if id == here { result.push((node,j)); break; }
                queue.extend(n.edges.iter().filter(|(a, _)| *a == id).map(|(_, b)| *b));
            }
        }
        result
    }

    /// The subnode that follows `at`: among its successors (subnodes run
    /// in parallel after a fork, such as weather tasks) the first with a
    /// continue spawner, else the first; at the node's `%end` the first
    /// subnode of the next node.
    pub fn next(&self, (node, sub): (usize, usize)) -> Option<(usize, usize)> {
        let n = &self.nodes[node];
        let id = n.subnodes[sub].id;
        let successors: Vec<usize> = n.edges.iter().filter(|(a, _)| *a == id).filter_map(|(_, b)| n.subnodes.iter().position(|s| s.id == *b)).collect();
        if let Some(j) = successors.iter().find(|j| n.subnodes[**j].continue_player.is_some()).or(successors.first()) {
            return Some((node, *j));
        }
        let at = self.order.iter().position(|x| *x == n.id)?;
        self.order[at + 1..].iter().find_map(|x| {
            let i = self.nodes.iter().position(|y| y.id == *x)?;
            Some((i, self.first(i)?))
        })
    }
}

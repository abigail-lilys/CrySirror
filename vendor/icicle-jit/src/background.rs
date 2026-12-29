//! Optional tier-two codegen for disjoint, already executable groups.
//! CLIF construction and every executable page change stay on the VM thread.
//! Workers only see owned IR, target settings and a stencil cache.
use super::*;
use cranelift_module::ModuleReloc;
use std::sync::{mpsc, Arc, Mutex};
use std::thread::{self, JoinHandle};

const MIN_QUEUE: usize = 16;

struct Ticket {
    func: FuncId,
    entries: Vec<u64>,
    // Compilation-group IDs increase monotonically until JIT::clear, which
    // also retires this entire pool. Reject invalidated or recompiled blocks.
    blocks: Vec<(usize, usize)>,
}

struct Task {
    ticket: Ticket,
    ir: codegen::ir::Function,
}

struct Code {
    ticket: Ticket,
    align: u64,
    bytes: Vec<u8>,
    relocs: Vec<ModuleReloc>,
}

pub(super) struct Pool {
    submit: Option<mpsc::Sender<Task>>,
    ready: mpsc::Receiver<ModuleResult<Code>>,
    threads: Vec<JoinHandle<()>>,
    pending: usize,
    published: usize,
    stale: usize,
}

impl Pool {
    fn start(module: &JITModule, count: usize) -> Self {
        let (tx, rx) = mpsc::channel::<Task>();
        let rx = Arc::new(Mutex::new(rx));
        let (done, ready) = mpsc::channel();
        let mut threads = Vec::new();
        for i in 0..count {
            let mut compiler = module.background_compiler();
            let work = rx.clone();
            let result = done.clone();
            let worker = thread::Builder::new()
                .name(format!("guest-codegen-{i}"))
                .spawn(move || {
                    let mut ctx = CodeContext::new();
                    loop {
                        let task = work.lock().unwrap().recv();
                        let Ok(Task { ticket, ir }) = task else { break };
                        ctx.clear();
                        ctx.func = ir;
                        let code = compiler.compile(&mut ctx).map(|()| {
                            let compiled = ctx.compiled_code().unwrap();
                            Code {
                                align: compiled.buffer.alignment as u64,
                                bytes: compiled.code_buffer().to_vec(),
                                relocs: compiled
                                    .buffer
                                    .relocs()
                                    .iter()
                                    .map(|r| {
                                        ModuleReloc::from_mach_reloc(r, &ctx.func, ticket.func)
                                    })
                                    .collect(),
                                ticket,
                            }
                        });
                        if result.send(code).is_err() {
                            break;
                        }
                    }
                });
            if let Ok(handle) = worker {
                threads.push(handle);
            }
        }
        Self {
            submit: Some(tx),
            ready,
            threads,
            pending: 0,
            published: 0,
            stale: 0,
        }
    }
}

impl Drop for Pool {
    fn drop(&mut self) {
        self.submit.take();
        for handle in self.threads.drain(..) {
            let _ = handle.join();
        }
    }
}

impl JIT {
    /// Returns (workers, jobs in flight, installed functions, stale results).
    pub fn join_stats(&self) -> (usize, usize, usize, usize) {
        self.background.as_ref().map_or((0, 0, 0, 0), |p| {
            (p.threads.len(), p.pending, p.published, p.stale)
        })
    }

    /// Retain all original entries during codegen. Saturation defers
    /// optimization until a later sample without stalling execution.
    pub fn queue_join(
        &mut self,
        blocks: &[IcicleBlock],
        ids: &[usize],
        workers: usize,
    ) -> ModuleResult<bool> {
        if self.background.is_none() {
            self.background = Some(Pool::start(&self.module, workers));
        }
        let pool = self.background.as_ref().unwrap();
        if pool.threads.is_empty() {
            self.join_entries(blocks, ids)?;
            return Ok(true);
        }
        if pool.pending >= MIN_QUEUE.max(pool.threads.len().saturating_mul(2)) {
            return Ok(false);
        }
        let target = CompilationTarget::new(blocks, ids);
        let Some(originals) = ids
            .iter()
            .map(|&id| self.block_mapping.get(&id).map(|&group| (id, group)))
            .collect::<Option<Vec<_>>>()
        else {
            return Ok(false);
        };
        let entries = target.entry_points().collect();
        let func = self.prepare_function(&target, false)?;
        let ticket = Ticket {
            func,
            entries,
            blocks: originals,
        };
        let ir = std::mem::replace(&mut self.code_ctx.func, codegen::ir::Function::new());
        let pool = self.background.as_mut().unwrap();
        if pool
            .submit
            .as_ref()
            .unwrap()
            .send(Task { ticket, ir })
            .is_err()
        {
            return Ok(false);
        }
        pool.pending += 1;
        Ok(true)
    }

    /// Call only between native invocations, on the owner of the JIT module.
    pub fn publish_joins(&mut self) -> ModuleResult<()> {
        while let Some(pool) = &mut self.background {
            let result = match pool.ready.try_recv() {
                Ok(result) => result,
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    pool.pending = 0;
                    break;
                }
            };
            pool.pending -= 1;
            let Code {
                ticket,
                align,
                bytes,
                relocs,
            } = result?;
            let Ticket {
                func,
                entries,
                blocks,
            } = ticket;
            if blocks
                .iter()
                .any(|(id, group)| self.block_mapping.get(id) != Some(group))
                || entries.iter().any(|pc| !self.entry_points.contains_key(pc))
            {
                pool.stale += 1;
                continue;
            }
            self.module
                .define_function_bytes(func, align, &bytes, &relocs)?;
            self.module.finalize_definitions()?;
            self.declared_functions
                .push((func, bytes.len() as u32, entries.clone()));
            pool.published += 1;
            let ids: Vec<_> = blocks.into_iter().map(|(id, _)| id).collect();
            self.publish(func, entries, &ids);
        }
        Ok(())
    }
}

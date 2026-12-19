//! A spawner is made by `Spawner::on_own_threads` or
//! `Spawner::on_calling_thread`, which say what kind of executor it hands
//! tasks to; a bare closure is not one.

use petritype::{FiringTask, NetBuilder, SpawnRefused};

fn main() {
    let mut net = NetBuilder::new().build().unwrap();
    let _ = net.set_spawner(|_task: FiringTask| -> Result<(), SpawnRefused> { Ok(()) });
}

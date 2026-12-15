use super::*;

#[test]
fn launcher_refreshes_preserve_explicit_install_order() {
    let worker = Worker::start().unwrap();
    let (release, gate) = crossbeam_channel::bounded(1);
    worker.send(move || gate.recv().unwrap());
    let (tx, rx) = unbounded();
    for index in 0..101 {
        let reply = tx.clone();
        worker.launcher(index != 50, move || reply.send(index).unwrap());
    }
    release.send(()).unwrap();
    drop(worker);
    let completed = rx.try_iter().collect::<Vec<_>>();
    println!("launcher_jobs={}", completed.len());
    assert_eq!(completed, [49, 50, 100]);
}

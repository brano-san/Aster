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

#[test]
fn stalled_registration_coalesces_toggles_before_shutdown() {
    let worker = Worker::start().unwrap();
    let (release, gate) = crossbeam_channel::bounded(1);
    let (tx, rx) = unbounded();
    let reply = tx.clone();
    worker.registration(move || { reply.send(0).unwrap(); gate.recv().unwrap(); });
    assert_eq!(rx.recv().unwrap(),0);
    for id in 1..=20 {
        let reply = tx.clone();
        worker.registration(move || reply.send(id).unwrap());
        worker.launcher(true, || {});
    }
    release.send(()).unwrap();
    drop(worker);
    let completed = rx.try_iter().collect::<Vec<_>>();
    eprintln!("MEASURE calls={}", 1+completed.len());
    assert_eq!(completed,[20]);
}

#[test]
fn registration_keeps_explicit_menu_boundaries() {
    let worker = Worker::start().unwrap();
    let (release, gate) = crossbeam_channel::bounded(1);
    worker.send(move || gate.recv().unwrap());
    let (tx, rx) = unbounded();
    for index in 0..5 {
        let reply = tx.clone();
        let job = move || reply.send(index).unwrap();
        if index == 2 { worker.launcher(false,job); } else { worker.registration(job); }
    }
    release.send(()).unwrap();
    drop(worker);
    assert_eq!(rx.try_iter().collect::<Vec<_>>(),[1,2,4]);
}

//! TrainManager/Train/TrainBase.cs UpdateSpeeds. Resolve travel limits
//! outwards from the mass centre, then conserve momentum only within each
//! contiguous group of couplers in contact.

use super::Car;

enum End {
    Front,
    Center,
    Rear,
}

fn constrain(cars: &mut [Car], index: usize, end: End) {
    let (a, b) = cars.split_at_mut(index + 1);
    let front = &mut a[index];
    let rear = &mut b[0];
    let [min, max] = front.spec.coupler.distances;
    let gap = front.center - rear.center - 0.5 * (front.spec.length + rear.spec.length);
    let correction = if gap < min {
        min - gap
    } else if gap > max && !front.roll.derailed && !rear.roll.derailed {
        max - gap
    } else {
        front.contact = false;
        return;
    };
    front.contact = true;
    match end {
        End::Center => {
            // Upstream issues 1258/1298. A compressed fixed-length
            // centre coupler shares momentum without displacing either car.
            if gap >= min || min < max {
                let t = correction / (front.mass() + rear.mass());
                front.center += t * rear.mass();
                rear.center -= t * front.mass();
            }
        }
        End::Front => front.center += correction + 0.0001 * correction.signum(),
        End::Rear => rear.center -= correction + 0.0001 * correction.signum(),
    }
}

pub(super) fn resolve(cars: &mut [Car]) {
    let mut mass = 0.;
    let mut center = 0.;
    for car in cars.iter() {
        mass += car.mass();
        center += car.center * car.mass();
    }
    center /= mass;
    let distance = |i: usize| (cars[i].center - center).abs();
    let nearest = |a: &usize, b: &usize| distance(*a).total_cmp(&distance(*b));
    let Some(primary) = (0..cars.len()).min_by(nearest) else {
        return;
    };
    let secondary = (primary.saturating_sub(1)..=(primary + 1).min(cars.len() - 1))
        .filter(|&i| i != primary)
        .min_by(nearest)
        .filter(|&i| distance(primary) > 0.25 * (distance(primary) + distance(i)))
        .unwrap_or(primary);
    let first = primary.min(secondary);
    let last = primary.max(secondary);
    if first != last {
        constrain(cars, first, End::Center);
    }
    for i in (0..first).rev() {
        constrain(cars, i, End::Front);
    }
    for i in last..cars.len() - 1 {
        constrain(cars, i, End::Rear);
    }
    for group in cars.chunk_by_mut(|a, _| a.contact) {
        if group.len() > 1 {
            let mut momentum = 0.;
            let mut mass = 0.;
            for car in group.iter() {
                momentum += car.speed * car.mass();
                mass += car.mass();
            }
            for car in group {
                car.speed = momentum / mass;
            }
        }
    }
}
